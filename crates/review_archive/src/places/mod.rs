//! Google Places, asked on the key the conductor hands the call (`sa_core::prices::KEY_HEADER`),
//! never one of the archive's: a place from what a person pastes (an id, a Maps URL, a share
//! link), and a place asked about again. Every answer is kept here by its request's SHA-256:
//! details for good, a search a day, each place a search found as its details. What a call
//! bought is tallied for the conductor to charge.

mod parse;

use std::{
	sync::{Arc, Mutex},
	time::Duration,
};

use jiff::{SignedDuration, Timestamp};
use parse::Parsed;
use review_archive_core::Rejected;
use sa_core::prices::{Item, KEY_REFUSED, KeyRefused, PlacesRequest, Units};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::{failure::PlacesError, store::Store};

const SEARCH_MASK: &str = "places.id,places.displayName,places.formattedAddress,places.location,places.addressComponents";
const DETAILS_MASK: &str = "id,displayName,formattedAddress,location,addressComponents";
/// A GMB created on Google today is findable by name tomorrow.
const SEARCH_AGE: SignedDuration = SignedDuration::from_hours(24);

/// What a call bought on the key it was handed, by item, and Google's refusal of that key.
#[derive(Clone, Debug, Default)]
pub struct Tally(Arc<Mutex<Told>>);
impl Tally {
	/// What the call bought on its key.
	pub fn bought(&self) -> Units {
		self.lock().bought.clone()
	}

	/// Google's refusal of the key, as the conductor reads it.
	pub fn refused(&self) -> Option<KeyRefused> {
		self.lock().refused.clone()
	}

	fn add(&self, sku: PlacesRequest) {
		*self.lock().bought.entry(Item::Places(sku)).or_default() += 1;
	}

	fn lock(&self) -> std::sync::MutexGuard<'_, Told> {
		self.0.lock().expect("held only to count or copy")
	}
}

/// What a call asks Places on: the key handed it, none when none was, and where what it buys is counted.
#[derive(Clone, Copy, Debug)]
pub struct Asked<'a> {
	/// The key handed the call.
	pub key: Option<&'a str>,
	/// Where what it buys is counted.
	pub tally: &'a Tally,
}

/// A Google place, as Places answers for it.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
	/// Google's id, the newer one where Google moved or merged it.
	pub place_id: String,
	/// Its display name.
	pub name: Option<String>,
	/// Its formatted address.
	pub address: Option<String>,
}

/// Google's Places API (New), at `base` (`…/v1/places`).
#[derive(Debug)]
pub struct Places {
	http: reqwest::Client,
	base: String,
}
impl Places {
	/// Places at `base`, `…/v1/places`.
	pub fn try_new(base: &str) -> eyre::Result<Self> {
		let http = reqwest::Client::builder().connect_timeout(Duration::from_secs(5)).timeout(Duration::from_secs(10)).build()?;
		Ok(Self {
			http,
			base: base.trim_end_matches('/').to_owned(),
		})
	}

	/// The place id in `input`, and the place when asked: a bare id with no key handed is taken
	/// unasked. One place only: an ambiguous name is refused with what it may mean.
	pub async fn resolve(&self, store: &Store, input: &str, asked: Asked<'_>) -> eyre::Result<(String, Option<Place>)> {
		match parsed(input).await? {
			Parsed::PlaceId(id) if asked.key.is_none() => Ok((id, None)),
			Parsed::PlaceId(id) | Parsed::Alias(id) => {
				let place = self.details(store, &id, false, asked).await?;
				Ok((place.place_id.clone(), Some(place)))
			}
			Parsed::Search { query, near } => match <[Place; 1]>::try_from(self.search(store, &query, near, asked).await?) {
				Ok([one]) => Ok((one.place_id.clone(), Some(one))),
				Err(many) => {
					let each = many
						.iter()
						.map(|p| [Some(p.place_id.as_str()), p.address.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(", "));
					Err(Rejected::invalid(format!("{} places are named {query:?}; add one by its id: {}", many.len(), each.collect::<Vec<_>>().join("; "))).into())
				}
			},
		}
	}

	/// The place with this id, under the id Google now gives it: a moved or merged place answers
	/// with its newer one. `afresh`: asked again whatever is kept.
	pub async fn details(&self, store: &Store, place_id: &str, afresh: bool, asked: Asked<'_>) -> eyre::Result<Place> {
		let url = format!("{}/{place_id}", self.base);
		let fresh_since = afresh.then(Timestamp::now);
		let json = self.ask(store, "GET", &url, DETAILS_MASK, "", PlacesRequest::Details, fresh_since, asked).await?;
		Ok(serde_json::from_value::<Hit>(json).map_err(PlacesError::from)?.into())
	}

	/// Every hit bearing the name searched for, best first; each kept as that place's details.
	async fn search(&self, store: &Store, query: &str, near: Option<(f64, f64)>, asked: Asked<'_>) -> eyre::Result<Vec<Place>> {
		#[derive(Deserialize)]
		struct Resp {
			#[serde(default)]
			places: Vec<serde_json::Value>,
		}

		let mut body = serde_json::json!({ "textQuery": query, "pageSize": 20 });
		if let Some((lat, lng)) = near {
			body["locationBias"] = serde_json::json!({ "circle": { "center": { "latitude": lat, "longitude": lng }, "radius": 500.0 } });
		}
		body.sort_all_objects(); // the cache's key, which no build's `serde_json/preserve_order` moves
		let (url, body) = (format!("{}:searchText", self.base), body.to_string());
		let json = self
			.ask(store, "POST", &url, SEARCH_MASK, &body, PlacesRequest::Search, Some(Timestamp::now() - SEARCH_AGE), asked)
			.await?;
		let mut named = Vec::new();
		for raw in serde_json::from_value::<Resp>(json).map_err(PlacesError::from)?.places {
			let hit: Hit = serde_json::from_value(raw.clone()).map_err(PlacesError::from)?;
			let details = format!("{}/{}", self.base, hit.id);
			store.keep_place_answer(&preimage("GET", &details, DETAILS_MASK, ""), &raw, Timestamp::now()).await?;
			let place = Place::from(hit);
			if place.name.as_ref().is_some_and(|n| n.eq_ignore_ascii_case(query)) {
				named.push(place);
			}
		}
		if named.is_empty() {
			return Err(Rejected::invalid(format!("Places found no place named {query:?}; paste a URL with its id")).into());
		}
		Ok(named)
	}

	/// The answer kept, unless fetched before `fresh_since`; else bought on the key handed.
	#[expect(clippy::too_many_arguments)]
	async fn ask(
		&self,
		store: &Store,
		method: &str,
		url: &str,
		mask: &str,
		body: &str,
		sku: PlacesRequest,
		fresh_since: Option<Timestamp>,
		asked: Asked<'_>,
	) -> eyre::Result<serde_json::Value> {
		let request = preimage(method, url, mask, body);
		if let Some((answer, fetched_at)) = store.place_answer(&request).await?
			&& fresh_since.is_none_or(|since| fetched_at >= since)
		{
			return Ok(answer);
		}
		let Some(key) = asked.key else {
			return Err(Rejected::invalid("asking Google Places takes a key the conductor hands, and it handed none").into());
		};
		let r = match method {
			"POST" => self.http.post(url).header(reqwest::header::CONTENT_TYPE, "application/json").body(body.to_owned()),
			"GET" => self.http.get(url),
			other => unreachable!("Places is asked by GET and POST only, not {other}"),
		};
		let resp = r.header("X-Goog-Api-Key", key).header("X-Goog-FieldMask", mask).send().await.map_err(PlacesError::from)?;
		let status = resp.status();
		let text = resp.text().await.map_err(PlacesError::from)?;
		tracing::info!(method, url, %status, "Places asked");
		if !status.is_success() {
			return Err(refused(asked.tally, method, url, status.as_u16(), text));
		}
		asked.tally.add(sku);
		let answer: serde_json::Value = serde_json::from_str(&text).map_err(PlacesError::from)?;
		store.keep_place_answer(&request, &answer, Timestamp::now()).await?;
		Ok(answer)
	}
}

#[derive(Debug, Default)]
struct Told {
	bought: Units,
	refused: Option<KeyRefused>,
}

/// What a request is kept under: its method, URL, field mask and body.
fn preimage(method: &str, url: &str, mask: &str, body: &str) -> String {
	format!("{method}\n{url}\n{mask}\n{body}")
}

/// The key a request's answer is kept under.
pub(crate) fn key_of(preimage: &str) -> [u8; 32] {
	Sha256::digest(preimage.as_bytes()).into()
}

/// A place Places does not know is the caller's mistake; anything else is the key's, told to the
/// conductor to read (an invalid key, a spent window, billing off).
fn refused(tally: &Tally, method: &str, url: &str, status: u16, body: String) -> eyre::Report {
	let about_the_key = body.contains("API_KEY_INVALID");
	match status {
		404 => Rejected::invalid(format!("Places knows no place at {url}")).into(),
		400 if !about_the_key => Rejected::invalid(format!("Places refused {method} {url}: {body}")).into(),
		_ => {
			let asked = format!("{method} {url}");
			tally.lock().refused = Some(KeyRefused {
				code: KEY_REFUSED.to_owned(),
				error: format!("Places refused {asked}: {status}"),
				status,
				body: body.clone(),
			});
			PlacesError::new_refused(asked, status, body).into()
		}
	}
}

async fn parsed(input: &str) -> eyre::Result<Parsed> {
	let mut expanded = input.trim().to_owned();
	for _ in 0..3 {
		if !["https://maps.app.goo.gl/", "https://share.google/", "https://www.google.com/share.google?"]
			.iter()
			.any(|p| expanded.starts_with(p))
		{
			break;
		}
		expanded = expand_short_link(&expanded).await?;
	}
	parse::parse(&expanded).map_err(|e| Rejected::invalid(format!("{e:#}")).into())
}

/// One hop: following further can land on consent.google.com instead of the place.
async fn expand_short_link(url: &str) -> eyre::Result<String> {
	let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build()?;
	let resp = client.get(url).send().await.map_err(PlacesError::from)?;
	let location = resp
		.headers()
		.get(reqwest::header::LOCATION)
		.ok_or_else(|| Rejected::invalid(format!("{url:?} answered {} without a redirect", resp.status())))?;
	Ok(location
		.to_str()
		.map_err(|e| Rejected::invalid(format!("{url:?} redirected to a non-UTF-8 location: {e}")))?
		.to_owned())
}

/// A place as Places spells it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Hit {
	id: String,
	display_name: Option<Text>,
	formatted_address: Option<String>,
}

#[derive(Deserialize)]
struct Text {
	text: String,
}

impl From<Hit> for Place {
	fn from(h: Hit) -> Self {
		Self {
			place_id: h.id,
			name: h.display_name.map(|t| t.text),
			address: h.formatted_address,
		}
	}
}
