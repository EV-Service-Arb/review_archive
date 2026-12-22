//! The client against the real router, served in-process on a temp archive. The browser
//! is never started: the worker's part is played by recording a scripted scan and
//! finishing the job through the store.

use std::{
	collections::BTreeSet,
	io::Read,
	sync::{Arc, Mutex},
	time::Duration,
};

use jiff::{SignedDuration, Timestamp};
use reqwest::StatusCode;
use review_archive::{
	Archive,
	config::Config,
	core::{
		Coverage, Known, Observed, OwnerPost, Scan, Target,
		dto::{
			Allowance, CaptureRequest, Country, Event, JobAccepted, JobStatus, LocationSummary, Managed, Me, NewTarget, NewWebhook, OnGoogle, Setting, Settings, SettingsPatch, Snapshot,
			TargetPatch, TrackPatch,
		},
		schedule::Schedule,
		walks::{Meter, Walks},
	},
	record::Recorder,
	sources::ReviewSource,
	store::{
		blobs::BlobStore,
		people::{Claim, Seen},
	},
};
use review_archive_client::{CapturePlace, Client};
use review_archive_server::{
	auth::Dev,
	http::{AppState, HttpConfig, router},
	worker::Signals,
};
use sa_auth::Signer;

/// The panel's signing key, and another under the same id that the archive does not hold.
const PANEL_KEY: &str = "panel:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
const FOREIGN_KEY: &str = "panel:AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=";
/// Who the test panel vouches for on a request: it signs for them and strips this.
const CALLER_HEADER: &str = "x-test-caller";
const ALICE: &str = "00000000-0000-0000-0000-0000000a11ce";
const BOB: &str = "00000000-0000-0000-0000-000000000b0b";
const CAROL: &str = "00000000-0000-0000-0000-0000000ca201";
const PLACE: &str = "ChIJLU7jZClu5kcR4PcOOO6p3I0";

/// A 1×1 PNG.
const PNG_1X1: &[u8] = &[
	0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15,
	0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e,
	0x44, 0xae, 0x42, 0x60, 0x82,
];

const TEST: &str = "00000000-0000-0000-0000-00000000007e";

/// A concierge account, as the panel's assertion names it.
#[derive(Clone, serde::Deserialize, serde::Serialize)]
struct Who {
	sub: String,
	email: String,
	verified: bool,
	name: String,
	permissions: Vec<String>,
}

impl Who {
	/// `{sub}@x.com`, verified, with no permissions.
	fn member(sub: &str) -> Self {
		Self {
			sub: sub.into(),
			email: format!("{sub}@x.com"),
			verified: true,
			name: sub.into(),
			permissions: vec![],
		}
	}

	fn may(self, permissions: &[&str]) -> Self {
		Self {
			permissions: permissions.iter().map(|p| (*p).to_owned()).collect(),
			..self
		}
	}
}

fn operator() -> Who {
	Who::member("root").may(&[sa_auth::Archive::Operate.as_str()])
}

fn sign(signer: &Signer, who: &Who, method: &str, path: &str, exp: i64) -> String {
	signer.sign(&sa_auth::Assertion {
		aud: sa_auth::Service::ReviewArchive,
		principal: sa_auth::Principal::User(sa_auth::User {
			sub: who.sub.clone(),
			email: who.email.clone(),
			email_verified: who.verified,
			name: who.name.clone(),
			permissions: who.permissions.iter().cloned().collect(),
			actor: None,
		}),
		method: method.into(),
		path: path.into(),
		exp,
	})
}

fn alive() -> i64 {
	Timestamp::now().as_second() + sa_auth::TTL
}

/// An HTTP client whose every request the test panel signs for `who`.
fn http_as(who: &Who) -> reqwest::Client {
	let headers = reqwest::header::HeaderMap::from_iter([(CALLER_HEADER.parse().unwrap(), serde_json::to_string(who).unwrap().parse().unwrap())]);
	reqwest::Client::builder().default_headers(headers).build().unwrap()
}

struct Env {
	dir: tempfile::TempDir,
	archive: Archive,
	signals: Arc<Signals>,
	signer: Arc<Signer>,
	base: String,
	/// The operator: may operate the archive, and nothing else.
	client: Client,
	server: tokio::task::JoinHandle<()>,
	/// What the conductor pushed last.
	mirror: Mutex<Snapshot>,
}
impl Env {
	fn caller(&self, who: &Who) -> Client {
		Client::ambient(http_as(who), &self.base).unwrap()
	}

	/// Someone signed in with no permissions here.
	fn member(&self, sub: &str) -> Client {
		self.caller(&Who::member(sub))
	}

	/// A person from before people had ids, nobody signed in as yet: their id.
	async fn unclaimed(&self, email: &str) -> i64 {
		let db = sqlx::SqlitePool::connect(&format!("sqlite://{}", self.dir.path().join("review_archive.db").display()))
			.await
			.unwrap();
		sqlx::query_scalar("INSERT INTO people (email, name, first_seen) VALUES (?, '', '2026-01-01T00:00:00Z') RETURNING id")
			.bind(email)
			.fetch_one(&db)
			.await
			.unwrap()
	}

	/// The conductor says `owner` manages `place` under `gmail`, verified, and holds tokens for its walks: the GMB's id.
	async fn gmb(&self, owner: &str, gmail: &str, place: &str) -> i64 {
		let snap = {
			let mut m = self.mirror.lock().unwrap();
			let gmail_id = m
				.gmbs
				.iter()
				.find(|g| g.gmail == gmail)
				.map_or_else(|| m.gmbs.iter().map(|g| g.gmail_id).max().unwrap_or(0) + 1, |g| g.gmail_id);
			let id = m.gmbs.len() as i64 + 1;
			m.gmbs.push(Managed {
				id,
				gmail_id,
				gmail: gmail.into(),
				owner: owner.parse().unwrap(),
				removed: false,
				enabled: true,
				place_id: place.into(),
				state: OnGoogle::Verified,
				country: Some(Country::US),
				name: format!("GBP {id}"),
				address: None,
			});
			m.allowances.entry(owner.parse().unwrap()).or_insert(Allowance::Steps(1000));
			m.clone()
		};
		self.archive.apply_snapshot(&snap).await.unwrap();
		snap.gmbs.last().unwrap().id
	}

	/// The conductor removes the GMB.
	async fn remove(&self, gmb: i64) {
		let snap = {
			let mut m = self.mirror.lock().unwrap();
			m.gmbs.iter_mut().find(|g| g.id == gmb).unwrap().removed = true;
			m.clone()
		};
		self.archive.apply_snapshot(&snap).await.unwrap();
	}
}

async fn env() -> Env {
	env_with(HttpConfig::default()).await
}

async fn env_with(http: HttpConfig) -> Env {
	let dir = tempfile::tempdir().unwrap();
	let mut config = Config {
		data_dir: Some(dir.path().to_owned()),
		..Config::default()
	};
	// the webhooks here point at loopback, which only a listed host may
	config.webhooks.allowed_hosts = vec!["127.0.0.1".into()];
	let archive = Archive::open(config).await.unwrap();
	let signals = Arc::new(Signals::default());
	let signer: Arc<Signer> = Arc::new(PANEL_KEY.parse().unwrap());
	let panel = {
		let signer = signer.clone();
		axum::middleware::from_fn(move |mut req: axum::extract::Request, next: axum::middleware::Next| {
			let signer = signer.clone();
			async move {
				if let Some(who) = req.headers_mut().remove(CALLER_HEADER) {
					let who: Who = serde_json::from_slice(who.as_bytes()).expect("http_as serialized it");
					let token = sign(&signer, &who, req.method().as_str(), req.uri().path(), alive());
					req.headers_mut().insert(sa_auth::HEADER, token.parse().expect("a JWS is base64url and dots"));
				}
				next.run(req).await
			}
		})
	};
	let verifier = sa_auth::Verifier::new(signer.public().parse().unwrap(), sa_auth::Service::ReviewArchive);
	let app = router(AppState::new(archive.clone(), verifier, signals.clone(), http), None, None).layer(panel);
	let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
	let base = format!("http://{}", listener.local_addr().unwrap());
	let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
	let client = Client::ambient(http_as(&operator()), &base).unwrap();
	Env {
		dir,
		archive,
		signals,
		signer,
		base,
		client,
		server,
		mirror: Mutex::new(Snapshot {
			gmbs: vec![],
			allowances: Default::default(),
			charges_through: 0,
		}),
	}
}

/// The place a member's GMB tracks.
async fn track_of(member: &Client, gmb: i64) -> review_archive::core::dto::TargetDto {
	member.my_overview().await.unwrap().into_iter().flat_map(|g| g.gmbs).find(|b| b.id == gmb).unwrap().track.target
}

/// The first GMB's place, as its member's overview shows it.
fn first(overview: &[review_archive::core::dto::GmailOverview]) -> &LocationSummary {
	&overview[0].gmbs[0].track
}

async fn id(c: &Client) -> i64 {
	c.me().await.unwrap().id
}

struct Listed(Vec<Observed>);

impl ReviewSource for Listed {
	async fn scan(&self, _: &Target, _: &Known, _: &mut Meter) -> eyre::Result<Scan> {
		Ok(Scan {
			reviews: self.0.clone(),
			coverage: Coverage::Complete,
			warnings: vec![],
			cut_after: None,
			listed: Some(u64::try_from(self.0.len()).unwrap()),
			rating: Some(4.5),
			deepest: false,
			post: None,
			header: None,
		})
	}
}

/// Lists nothing it could judge by, and shows an owner's post.
/// A source that fails with a two-line reason.
struct Fails;

impl ReviewSource for Fails {
	async fn scan(&self, _: &Target, _: &Known, _: &mut Meter) -> eyre::Result<Scan> {
		Err(eyre::eyre!("the page did not load\nsecond line"))
	}
}

/// Shows its place's header, and no reviews.
struct Headed(sa_wire::feeds::Header);

impl ReviewSource for Headed {
	async fn scan(&self, _: &Target, _: &Known, _: &mut Meter) -> eyre::Result<Scan> {
		Ok(Scan {
			reviews: vec![],
			coverage: Coverage::DownTo(None),
			warnings: vec![],
			cut_after: None,
			listed: None,
			rating: None,
			deepest: false,
			post: None,
			header: Some(self.0.clone()),
		})
	}
}

struct Posted(OwnerPost);

impl ReviewSource for Posted {
	async fn scan(&self, _: &Target, _: &Known, _: &mut Meter) -> eyre::Result<Scan> {
		Ok(Scan {
			reviews: vec![],
			coverage: Coverage::DownTo(None),
			warnings: vec![],
			cut_after: None,
			listed: None,
			rating: None,
			deepest: false,
			post: Some(self.0.clone()),
			header: None,
		})
	}
}

fn review(id: &str) -> Observed {
	Observed {
		source_review_id: id.into(),
		author: format!("author {id}"),
		rating: Some(5),
		text: Some("Lovely".into()),
		..Default::default()
	}
}

/// What the worker would do with the oldest queued job: scan (scripted here) and finish it.
async fn work_one(e: &Env, reviews: Vec<Observed>) -> i64 {
	let store = e.archive.store().unwrap();
	let job = store.claim_job(Timestamp::now()).await.unwrap().expect("a queued job");
	let target = store.target(job.target).await.unwrap();
	let rec = e.archive.record(&Listed(reviews), &target).await.unwrap();
	store.finish_job(job.id, JobStatus::Done, Some(rec.run), None, &rec.seen, Timestamp::now()).await.unwrap();
	e.signals.job_finished.send_modify(|n| *n += 1);
	job.id
}

#[tokio::test]
async fn targets_crud_and_errors() {
	let e = env().await;
	let t = e
		.client
		.add_target(&NewTarget {
			place: Some(PLACE.into()),
			label: Some("Tour Eiffel".into()),
			lang: Some("fr".into()),
			interval: Some("12h".into()),
			..Default::default()
		})
		.await
		.unwrap();
	assert_eq!((t.label.as_str(), t.interval_secs, t.enabled), ("Tour Eiffel", 12 * 3600, true));
	assert_eq!(e.client.list_targets().await.unwrap(), vec![t.clone()]);

	let detail = e.client.get_target(t.id).await.unwrap();
	assert_eq!((detail.reviews, detail.last_run), (0, None));
	assert!(detail.next_scan_at.is_some(), "never scanned: due now");

	let patched = e
		.client
		.patch_target(
			t.id,
			&TargetPatch {
				label: Some("Eiffel".into()),
				interval: Some("1d".into()),
				..Default::default()
			},
		)
		.await
		.unwrap();
	assert_eq!((patched.label.as_str(), patched.interval_secs, patched.lang.as_str()), ("Eiffel", 86_400, "fr"));
	let disabled = e.client.disable_target(t.id).await.unwrap();
	assert!(!disabled.enabled);
	assert_eq!(e.client.get_target(t.id).await.unwrap().next_scan_at, None);

	// the caller's mistakes are 4xx with a reason, not 500s
	let too_often = e
		.client
		.patch_target(
			t.id,
			&TargetPatch {
				interval: Some("10m".into()),
				..Default::default()
			},
		)
		.await
		.unwrap_err();
	assert_eq!(too_often.status(), Some(StatusCode::BAD_REQUEST));
	assert!(too_often.to_string().contains("at least 1h"), "{too_often}");
	assert_eq!(e.client.get_target(999).await.unwrap_err().status(), Some(StatusCode::NOT_FOUND));
	assert_eq!(e.client.list_runs(999, None).await.unwrap_err().status(), Some(StatusCode::NOT_FOUND));
	assert_eq!(e.client.scan_target(999).await.unwrap_err().status(), Some(StatusCode::NOT_FOUND));
	let not_a_place = e
		.client
		.add_target(&NewTarget {
			place: Some("cafe".into()),
			..Default::default()
		})
		.await
		.unwrap_err();
	assert_eq!(not_a_place.status(), Some(StatusCode::BAD_REQUEST));

	e.server.abort();
}

#[tokio::test]
async fn scans_and_captures_are_jobs_with_their_reviews() {
	let e = env().await;
	let t = e
		.client
		.add_target(&NewTarget {
			place: Some(PLACE.into()),
			..Default::default()
		})
		.await
		.unwrap();

	// a scan now: queued until the worker takes it
	let job = e.client.scan_target(t.id).await.unwrap().job_id;
	assert_eq!(e.client.get_job(job).await.unwrap().status, JobStatus::Queued);
	work_one(&e, vec![review("a"), review("b")]).await;
	let done = e.client.get_job(job).await.unwrap();
	assert_eq!(done.status, JobStatus::Done);
	let reviews = done.reviews.unwrap();
	assert_eq!(reviews.iter().map(|r| r.source_review_id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
	assert_eq!(done.run.unwrap().counts.new, 2);
	let runs = e.client.list_runs(t.id, Some(5)).await.unwrap();
	assert_eq!(runs.len(), 1);

	let detail = e.client.get_review(reviews[0].id).await.unwrap();
	assert_eq!(detail.versions.len(), 1);
	assert!(detail.captures.is_empty());

	// an ad-hoc capture of the same place goes under the same target, and ?wait returns it
	let req = CaptureRequest {
		place: Some(PLACE.into()),
		limits: review_archive::core::dto::CaptureLimits {
			max_reviews: Some(5),
			..Default::default()
		},
		..Default::default()
	};
	let waiting = {
		let client = e.client.clone();
		let req = req.clone();
		tokio::spawn(async move { client.capture_place(Some(10), &req).await })
	};
	// wait for the capture to be queued, then do the worker's part
	let mut queued = false;
	for _ in 0..100 {
		if e.archive.store().unwrap().job(job + 1).await.unwrap().is_some() {
			queued = true;
			break;
		}
		tokio::time::sleep(Duration::from_millis(20)).await;
	}
	assert!(queued);
	work_one(&e, vec![review("c"), review("a")]).await;
	let CapturePlace::Ok(capture) = waiting.await.unwrap().unwrap() else {
		panic!("finished within the wait")
	};
	assert_eq!(capture.target_id, t.id);
	assert_eq!(capture.reviews.unwrap().iter().map(|r| r.source_review_id.as_str()).collect::<Vec<_>>(), ["c", "a"]);

	// no wait: 202 and a job id; a new place gets an implicit, disabled target
	let other = CaptureRequest {
		place: Some("ChIJotherotherotherother".into()),
		..Default::default()
	};
	let CapturePlace::Accepted(JobAccepted { job_id: id }) = e.client.capture_place(None, &other).await.unwrap() else {
		panic!("nothing works the queue here")
	};
	let implicit = e.client.get_target(e.client.get_job(id).await.unwrap().target_id).await.unwrap();
	assert_eq!(
		(implicit.target.enabled, implicit.target.label.as_str()),
		(false, "ChIJotherotherotherother"),
		"named by its first walk"
	);
	let bad = e.client.capture_place(None, &CaptureRequest::default()).await.unwrap_err();
	assert_eq!(bad.status(), Some(StatusCode::BAD_REQUEST));

	// export.zip: the manifest lists the target's reviews
	let zip = e.client.export_zip(t.id, None).await.unwrap();
	let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip)).unwrap();
	let mut manifest = String::new();
	archive.by_name("manifest.json").unwrap().read_to_string(&mut manifest).unwrap();
	let manifest: serde_json::Value = serde_json::from_str(&manifest).unwrap();
	assert_eq!(manifest["reviews"].as_array().unwrap().len(), 3);
	assert_eq!(e.client.export_zip(999, None).await.unwrap_err().status(), Some(StatusCode::NOT_FOUND));
	e.server.abort();
}

#[tokio::test]
async fn webhooks() {
	let e = env().await;
	let hook = e
		.client
		.add_webhook(&NewWebhook {
			url: "http://127.0.0.1:9/hook".into(),
			events: vec![Event::ReviewNew, Event::RunFailed],
			secret: "0123456789abcdef".into(),
		})
		.await
		.unwrap();
	assert_eq!(hook.events, [Event::ReviewNew, Event::RunFailed]);
	let listed = e.client.list_webhooks().await.unwrap();
	assert_eq!(listed, vec![hook.clone()]);
	assert!(!serde_json::to_string(&listed).unwrap().contains("0123456789abcdef"), "the secret is never returned");
	let weak = e
		.client
		.add_webhook(&NewWebhook {
			url: "ftp://example.com".into(),
			events: vec![Event::ReviewNew],
			secret: "0123456789abcdef".into(),
		})
		.await
		.unwrap_err();
	assert_eq!(weak.status(), Some(StatusCode::BAD_REQUEST));
	e.client.delete_webhook(hook.id).await.unwrap();
	assert_eq!(e.client.delete_webhook(hook.id).await.unwrap_err().status(), Some(StatusCode::NOT_FOUND));

	e.server.abort();
}

fn captured(id: &str) -> Observed {
	Observed {
		capture: Some(review_archive::core::Capture {
			png: PNG_1X1.to_vec(),
			captured_at: "2026-09-01T10:00:00Z".parse().unwrap(),
			page_url: "https://www.google.com/maps/place/x".into(),
			geometry: String::new(),
		}),
		..review(id)
	}
}

async fn add_place(e: &Env) -> i64 {
	e.client
		.add_target(&NewTarget {
			place: Some(PLACE.into()),
			..Default::default()
		})
		.await
		.unwrap()
		.id
}

/// Records a scripted scan of the target, as the worker would.
async fn record(e: &Env, target: i64, reviews: Vec<Observed>) {
	let t = e.archive.target(review_archive::core::TargetId(target)).await.unwrap();
	e.archive.record(&Listed(reviews), &t).await.unwrap();
}

#[tokio::test]
async fn every_route_but_health_wants_an_assertion() {
	let e = env().await;
	let http = reqwest::Client::new();
	let routes = [
		("GET", "/targets"),
		("POST", "/targets"),
		("GET", "/targets/1"),
		("PATCH", "/targets/1"),
		("DELETE", "/targets/1"),
		("GET", "/targets/1/reviews"),
		("GET", "/targets/1/runs"),
		("POST", "/targets/1/scan"),
		("GET", "/targets/1/export.zip"),
		("POST", "/captures"),
		("GET", &format!("/captures/{}.webp", "0".repeat(64))),
		("GET", "/jobs/1"),
		("GET", "/reviews/1"),
		("GET", "/stats"),
		("GET", "/webhooks"),
		("POST", "/webhooks"),
		("DELETE", "/webhooks/1"),
		("GET", "/me"),
		("GET", "/me/overview"),
		("GET", "/me/gmbs"),
		("GET", "/me/events"),
		("PATCH", "/me/gmbs/1/tracks/1"),
		("GET", "/me/gmbs/1/tracks/1/board"),
		("PUT", "/me/gmbs/1/reinstatements/1"),
		("DELETE", "/me/gmbs/1/reinstatements/1"),
		("PUT", "/api/conductor/gmbs"),
		("GET", "/api/conductor/charges"),
		("GET", "/api/conductor/usage"),
		("GET", "/api/conductor/reviews"),
		("GET", "/api/conductor/gmbs/1/gone"),
		("GET", "/api/conductor/notifications"),
		("GET", "/api/conductor/changes"),
		("GET", &format!("/api/conductor/captures/{}.png", "0".repeat(64))),
		("GET", "/dashboards"),
		("GET", "/openapi.json"),
	];
	for (method, path) in routes {
		let resp = http
			.request(method.parse().unwrap(), format!("{}{path}", e.base))
			.json(&serde_json::json!({}))
			.send()
			.await
			.unwrap();
		assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "{method} {path}");
	}
	assert_eq!(reqwest::get(format!("{}/health", e.base)).await.unwrap().status(), StatusCode::OK);
	e.server.abort();
}

/// An assertion is for the one request it was signed for: not another path, not another method.
#[tokio::test]
async fn an_assertion_replayed_on_another_request_is_refused() {
	let e = env().await;
	let alice = Who::member(ALICE);
	let http = reqwest::Client::new();
	let send = async |method: &str, path: &str, token: &str| {
		http.request(method.parse().unwrap(), format!("{}{path}", e.base))
			.header(sa_auth::HEADER, token)
			.json(&serde_json::json!({}))
			.send()
			.await
			.unwrap()
			.status()
	};
	let me = sign(&e.signer, &alice, "GET", "/me", alive());
	assert_eq!(send("GET", "/me", &me).await, StatusCode::OK);
	assert_eq!(send("GET", "/me/overview", &me).await, StatusCode::UNAUTHORIZED);
	let settings = sign(&e.signer, &alice, "GET", "/me/settings", alive());
	assert_eq!(send("DELETE", "/me/settings", &settings).await, StatusCode::UNAUTHORIZED);
	e.server.abort();
}

#[tokio::test]
async fn a_forged_or_expired_assertion_is_no_sign_in() {
	let e = env().await;
	let alice = Who::member(ALICE);
	let foreign: Signer = FOREIGN_KEY.parse().unwrap();
	let unknown: Signer = FOREIGN_KEY.replacen("panel", "other", 1).parse().unwrap();
	for token in [
		sign(&foreign, &alice, "GET", "/me", alive()),
		sign(&unknown, &alice, "GET", "/me", alive()),
		sign(&e.signer, &alice, "GET", "/me", Timestamp::now().as_second() - 1),
		"not.a.jws".to_owned(),
	] {
		let resp = reqwest::Client::new().get(format!("{}/me", e.base)).header(sa_auth::HEADER, &token).send().await.unwrap();
		assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "{token}");
	}
	e.server.abort();
}

/// Every other `/targets/{id}/…` route says 404 for a target that does not exist.
#[tokio::test]
async fn reviews_of_an_unknown_target_are_a_404() {
	let e = env().await;
	let err = e.client.list_reviews(999, None, None).await.unwrap_err();
	assert_eq!(err.status(), Some(StatusCode::NOT_FOUND), "{err}");
	e.server.abort();
}

/// An interval that parses but does not fit the database is the caller's mistake: 400 with
/// the reason, not a 500 reported to Sentry.
#[tokio::test]
async fn an_interval_too_large_to_store_is_a_400() {
	let e = env().await;
	let huge = "9223372036854775808"; // seconds; one past i64::MAX
	let add = e
		.client
		.add_target(&NewTarget {
			place: Some(PLACE.into()),
			interval: Some(huge.into()),
			..Default::default()
		})
		.await
		.unwrap_err();
	assert_eq!(add.status(), Some(StatusCode::BAD_REQUEST), "POST /targets: {add}");

	let id = add_place(&e).await;
	let patch = e
		.client
		.patch_target(
			id,
			&TargetPatch {
				interval: Some(huge.into()),
				..Default::default()
			},
		)
		.await
		.unwrap_err();
	assert_eq!(patch.status(), Some(StatusCode::BAD_REQUEST), "PATCH /targets/{id}: {patch}");
	e.server.abort();
}

/// The API speaks JSON in and out, errors included: a body or a query it cannot read is
/// refused `{"code": "bad_request", "error": …}`.
#[tokio::test]
async fn an_unreadable_body_or_query_gets_a_json_error_body() {
	let e = env().await;
	let http = http_as(&operator());
	let bad_body = http
		.post(format!("{}/targets", e.base))
		.header("content-type", "application/json")
		.body("{not json")
		.send()
		.await
		.unwrap();
	assert!(bad_body.status().is_client_error(), "{}", bad_body.status());
	assert_eq!(bad_body.json::<serde_json::Value>().await.unwrap()["code"], "bad_request");

	let bad_query = http.get(format!("{}/targets/1/reviews?gone=maybe", e.base)).send().await.unwrap();
	assert!(bad_query.status().is_client_error(), "{}", bad_query.status());
	assert_eq!(bad_query.json::<serde_json::Value>().await.unwrap()["code"], "bad_request");
	e.server.abort();
}

#[tokio::test]
async fn a_capture_is_served_only_once_recorded_and_by_its_exact_name() {
	let e = env().await;
	let t = add_place(&e).await;
	record(&e, t, vec![captured("a")]).await;
	let a = e.client.list_reviews(t, None, None).await.unwrap().remove(0);
	let sha = a.capture_sha256.clone().expect("a capture was recorded");
	assert_eq!(a.capture_url.as_deref(), Some(format!("/captures/{sha}.webp").as_str()));

	let webp = e.client.capture_webp(&format!("{sha}.webp")).await.unwrap();
	assert_eq!((&webp[..4], &webp[8..12]), (&b"RIFF"[..], &b"WEBP"[..]));
	let blobs = review_archive::store::blobs::BlobStore::new(e.dir.path().join("blobs"));
	assert_eq!(webp, std::fs::read(blobs.path_of(&sha).unwrap()).unwrap());

	// a file in the blob dir that no capture row names is not served
	let stray = blobs.put(b"not a recorded capture").await.unwrap();
	assert_eq!(e.client.capture_webp(&format!("{stray}.webp")).await.unwrap_err().status(), Some(StatusCode::NOT_FOUND));
	let never_recorded = format!("{}.webp", "0".repeat(64));
	assert_eq!(e.client.capture_webp(&never_recorded).await.unwrap_err().status(), Some(StatusCode::NOT_FOUND));
	assert_eq!(e.client.capture_webp(&sha).await.unwrap_err().status(), Some(StatusCode::NOT_FOUND));
	assert_eq!(
		e.client.capture_webp(&format!("{}.webp", sha.to_uppercase())).await.unwrap_err().status(),
		Some(StatusCode::NOT_FOUND)
	);
	e.server.abort();
}

#[tokio::test]
async fn export_zip_holds_each_first_capture_under_its_manifest_name() {
	let e = env().await;
	let t = add_place(&e).await;
	record(&e, t, vec![captured("a"), review("b")]).await;
	let a = e.client.list_reviews(t, None, None).await.unwrap().into_iter().find(|r| r.source_review_id == "a").unwrap();

	let zip = e.client.export_zip(t, None).await.unwrap();
	let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip)).unwrap();
	let mut manifest = String::new();
	archive.by_name("manifest.json").unwrap().read_to_string(&mut manifest).unwrap();
	let manifest: serde_json::Value = serde_json::from_str(&manifest).unwrap();
	let files: Vec<(String, Option<String>)> = manifest["reviews"]
		.as_array()
		.unwrap()
		.iter()
		.map(|r| (r["source_review_id"].as_str().unwrap().to_owned(), r["capture"].as_str().map(str::to_owned)))
		.collect();
	let a_file = files.iter().find(|(id, _)| id == "a").unwrap().1.clone().expect("a has a capture in the export");
	assert!(a_file.starts_with("captures/"), "{a_file}");
	assert!(a_file.ends_with(".webp"), "{a_file}");
	assert_eq!(files.iter().find(|(id, _)| id == "b").unwrap().1, None, "no capture, no file");
	assert_eq!(archive.len(), 2, "the manifest and a's capture");

	let mut in_zip = Vec::new();
	archive.by_name(&a_file).unwrap().read_to_end(&mut in_zip).unwrap();
	assert_eq!(in_zip, e.client.capture_webp(&format!("{}.webp", a.capture_sha256.as_deref().unwrap())).await.unwrap());

	// `since` filters on first sight: nothing was first seen in the future
	let later = e.client.export_zip(t, Some("2999-01-01")).await.unwrap();
	let mut later = zip::ZipArchive::new(std::io::Cursor::new(later)).unwrap();
	let mut manifest = String::new();
	later.by_name("manifest.json").unwrap().read_to_string(&mut manifest).unwrap();
	let manifest: serde_json::Value = serde_json::from_str(&manifest).unwrap();
	assert_eq!(manifest["reviews"].as_array().unwrap().len(), 0);
	assert_eq!(e.client.export_zip(t, Some("yesterday")).await.unwrap_err().status(), Some(StatusCode::BAD_REQUEST));
	e.server.abort();
}

#[tokio::test]
async fn patch_changes_only_what_it_names_and_delete_only_disables() {
	let e = env().await;
	let t = e
		.client
		.add_target(&NewTarget {
			place: Some(PLACE.into()),
			label: Some("Eiffel".into()),
			lang: Some("fr".into()),
			..Default::default()
		})
		.await
		.unwrap();

	let same = e.client.patch_target(t.id, &TargetPatch::default()).await.unwrap();
	assert_eq!(same, t, "an empty patch changes nothing");

	let gone = e.client.disable_target(t.id).await.unwrap();
	let gone_again = e.client.disable_target(t.id).await.unwrap();
	assert_eq!((gone.enabled, gone_again.enabled), (false, false), "DELETE is idempotent");
	assert_eq!(e.client.list_targets().await.unwrap().len(), 1, "a deleted target is kept");

	let back = e
		.client
		.patch_target(
			t.id,
			&TargetPatch {
				enabled: Some(true),
				..Default::default()
			},
		)
		.await
		.unwrap();
	assert_eq!((back.enabled, back.label.as_str(), back.lang.as_str()), (true, "Eiffel", "fr"));

	assert_eq!(e.client.patch_target(999, &TargetPatch::default()).await.unwrap_err().status(), Some(StatusCode::NOT_FOUND));
	assert_eq!(e.client.disable_target(999).await.unwrap_err().status(), Some(StatusCode::NOT_FOUND));
	let bad = e
		.client
		.patch_target(
			t.id,
			&TargetPatch {
				interval: Some("soon".into()),
				..Default::default()
			},
		)
		.await
		.unwrap_err();
	assert_eq!(bad.status(), Some(StatusCode::BAD_REQUEST));
	e.server.abort();
}

#[tokio::test]
async fn stats_come_back_as_json_through_the_client_and_as_csv_on_request() {
	let e = env().await;
	let t = add_place(&e).await;
	record(&e, t, vec![review("a"), review("b")]).await;
	// the UTC day the archive recorded them on
	let today = e.client.list_reviews(t, None, None).await.unwrap()[0].first_seen[..10].to_owned();

	let rows = e.client.stats(Some(&today), Some(t), Some(&today)).await.unwrap();
	assert_eq!(rows.len(), 1, "{rows:?}");
	assert_eq!((rows[0].day.as_str(), rows[0].new, rows[0].histogram), (today.as_str(), 2, [0, 0, 0, 0, 2]));
	assert_eq!(rows[0].mean_rating, Some(5.0));
	assert!(e.client.stats(Some("2999-01-01"), Some(t), None).await.unwrap().is_empty());

	let csv = http_as(&operator())
		.get(format!("{}/stats?target={t}", e.base))
		.header("accept", "text/csv")
		.send()
		.await
		.unwrap();
	assert!(csv.headers()["content-type"].to_str().unwrap().starts_with("text/csv"));
	let csv = csv.text().await.unwrap();
	assert_eq!(
		csv.lines().collect::<Vec<_>>(),
		[
			"target_id,day,new,changed,gone,mean_rating,stars_1,stars_2,stars_3,stars_4,stars_5",
			&format!("{t},{today},2,0,0,5.000,0,0,0,0,2"),
		]
	);
	e.server.abort();
}

/// A request past `http.request_timeout` is refused like any other: a code the client reads.
#[tokio::test]
async fn a_request_past_its_time_is_refused_timed_out() {
	let e = env_with(HttpConfig {
		request_timeout: "1s".into(),
		..HttpConfig::default()
	})
	.await;
	add_place(&e).await;
	let req = CaptureRequest {
		place: Some(PLACE.into()),
		..Default::default()
	};
	match e.client.capture_place(Some(60), &req).await {
		Err(review_archive_client::Error::Api { status, code, .. }) => assert_eq!((status, code.as_str()), (StatusCode::REQUEST_TIMEOUT, "timed_out")),
		other => panic!("nothing works the queue, so the wait outlives the request: {other:?}"),
	}
	e.server.abort();
}

/// A member reads the runs of a place they track, and of no other.
#[tokio::test]
async fn a_member_reads_the_runs_of_their_tracks() {
	let e = env().await;
	let (alice, bob) = (e.member(ALICE), e.member(BOB));
	let g = e.gmb(ALICE, "alice@gmail.com", PLACE).await;
	let t = track_of(&alice, g).await.id;
	record(&e, t, vec![review("a")]).await;
	assert_eq!(alice.track_runs(g, t, Some(5)).await.unwrap().len(), 1);
	assert_eq!(bob.track_runs(g, t, Some(5)).await.unwrap_err().status(), Some(StatusCode::NOT_FOUND));
	e.server.abort();
}

/// `?wait=` far beyond the 120 s cap is capped, not added to the clock as is.
#[tokio::test]
async fn a_wait_beyond_the_cap_still_answers_when_the_job_ends() {
	let e = env().await;
	add_place(&e).await;
	let req = CaptureRequest {
		place: Some(PLACE.into()),
		..Default::default()
	};
	let waiting = {
		let client = e.client.clone();
		tokio::spawn(async move { client.capture_place(Some(u64::MAX), &req).await })
	};
	let store = e.archive.store().unwrap();
	let mut queued = false;
	for _ in 0..100 {
		if store.job(1).await.unwrap().is_some() {
			queued = true;
			break;
		}
		tokio::time::sleep(Duration::from_millis(20)).await;
	}
	assert!(queued, "the capture was queued");
	work_one(&e, vec![review("a")]).await;
	let got = tokio::time::timeout(Duration::from_secs(10), waiting).await.expect("answered once the job ended").unwrap();
	assert!(matches!(got, Ok(CapturePlace::Ok(ref job)) if job.status == JobStatus::Done), "{got:?}");
	e.server.abort();
}

/// The archive's own routes are for whoever may operate it.
#[tokio::test]
async fn archive_routes_need_archive_operate() {
	let e = env().await;
	let c = e.member(ALICE);
	assert_eq!(c.list_targets().await.unwrap_err().status(), Some(StatusCode::FORBIDDEN));
	assert_eq!(c.list_webhooks().await.unwrap_err().status(), Some(StatusCode::FORBIDDEN));
	assert_eq!(c.export_zip(1, None).await.unwrap_err().status(), Some(StatusCode::FORBIDDEN));
	assert_eq!(e.client.list_targets().await.unwrap(), vec![]);
	e.server.abort();
}

/// The conductor's change feed tells a write by the tables it committed to, and a read names the
/// tables it read: a write through the API refreshes the reads of what it touched, and only those.
#[tokio::test]
async fn a_write_is_told_on_the_feed_by_the_tables_a_read_names() {
	let e = env().await;
	let alice = e.member(ALICE);
	let g = e.gmb(ALICE, "alice@gmail.com", PLACE).await;
	let t = track_of(&alice, g).await.id;
	let board = http_as(&Who::member(ALICE)).get(format!("{}/me/gmbs/{g}/tracks/{t}/board", e.base)).send().await.unwrap();
	let read: Vec<String> = board.headers()["x-sa-reads"].to_str().unwrap().split(", ").map(str::to_owned).collect();
	assert!(read.iter().any(|r| r == "review_archive.tracks"), "{read:?}");

	let feed = sa_wire::feeds::CHANGES;
	let conductor = e.signer.sign(&sa_auth::Assertion {
		aud: sa_auth::Service::ReviewArchive,
		principal: sa_auth::Principal::Conductor,
		method: "GET".into(),
		path: feed.into(),
		exp: alive(),
	});
	let mut feed = reqwest::Client::new().get(format!("{}{feed}", e.base)).header(sa_auth::HEADER, conductor).send().await.unwrap();
	assert_eq!(feed.status(), StatusCode::OK);
	let mut lines = String::new();
	let mut next = async || {
		while !lines.contains('\n') {
			lines.push_str(std::str::from_utf8(&feed.chunk().await.unwrap().expect("the feed stays open")).unwrap());
		}
		let (line, rest) = lines.split_once('\n').unwrap();
		let line: sa_wire::feeds::Line = serde_json::from_str(line).unwrap();
		lines = rest.to_owned();
		line
	};
	assert_eq!(next().await, sa_wire::feeds::Line::Resync, "a reader reads all first");

	let favorite = TrackPatch {
		favorite: Some(true),
		..Default::default()
	};
	alice.patch_track(g, t, &favorite).await.unwrap();
	let mut told = BTreeSet::new();
	while let Ok(line) = tokio::time::timeout(Duration::from_millis(500), next()).await {
		let sa_wire::feeds::Line::Changed { topic } = line else { panic!("{line:?} amid a write") };
		told.insert(topic);
	}
	assert_eq!(told, ["review_archive.tracks".to_owned()].into(), "the write's tables, and only those");
	e.server.abort();
}

/// A read names the tables its handler read, for the conductor to re-read it by: who is calling
/// is the gate's to find, so a sign-in that claims a person does not refresh every member's screen.
#[tokio::test]
async fn a_read_names_its_tables_and_not_the_callers() {
	let e = env().await;
	let read = http_as(&Who::member(ALICE)).get(format!("{}/layouts/ra-location", e.base)).send().await.unwrap();
	assert_eq!(read.status(), StatusCode::OK);
	assert_eq!(read.headers()["x-sa-reads"], "review_archive.layouts");
	e.server.abort();
}

/// `/me` is anyone signed in, with no permission at all.
#[tokio::test]
async fn me_is_open_to_anyone_signed_in() {
	let e = env().await;
	let alice = e.member(ALICE);
	let me = alice.me().await.unwrap();
	assert_eq!(
		me,
		Me {
			id: me.id,
			email: format!("{ALICE}@x.com"),
			name: ALICE.into(),
			permissions: vec![],
		}
	);
	assert_eq!(alice.my_overview().await.unwrap(), vec![]);
	e.server.abort();
}

/// Rows from before people had ids go to the first sign-in with their address that concierge
/// verified.
#[tokio::test]
async fn an_unverified_sign_in_cannot_claim_its_addresss_rows() {
	let e = env().await;
	let carol = e.unclaimed("carol@x.com").await;
	let unverified = Who {
		verified: false,
		..Who::member("carol")
	};
	assert_eq!(e.caller(&unverified).me().await.unwrap_err().status(), Some(StatusCode::FORBIDDEN));
	assert_eq!(id(&e.member("carol")).await, carol);
	e.server.abort();
}

/// With another account already holding the address, whose the rows are is not for a sign-in to say.
#[tokio::test]
async fn an_address_another_account_holds_cannot_be_claimed() {
	let e = env().await;
	e.member("dan").me().await.unwrap();
	e.unclaimed("dan@x.com").await;
	let twin = Who {
		sub: "dan-twin".into(),
		..Who::member("dan")
	};
	assert_eq!(e.caller(&twin).me().await.unwrap_err().status(), Some(StatusCode::FORBIDDEN));
	e.server.abort();
}

/// The `--dev-member` the dev tests sign for, holding nothing.
fn test_user() -> sa_auth::User {
	sa_auth::User {
		sub: TEST.into(),
		email: "test@localhost".into(),
		email_verified: true,
		name: "test".into(),
		permissions: Vec::<String>::new().into_iter().collect(),
		actor: None,
	}
}

/// `serve --dev-member`: every request is that member, so a dashboard runs without the panel.
#[tokio::test]
async fn a_dev_member_stands_in_for_a_missing_sign_in() {
	let dir = tempfile::tempdir().unwrap();
	let config = Config {
		data_dir: Some(dir.path().to_owned()),
		..Config::default()
	};
	let archive = Archive::open(config).await.unwrap();
	let seen = Seen {
		sub: TEST,
		email: "test@localhost",
		email_verified: true,
		name: "test",
	};
	let Claim::Person(_) = archive.person(&seen).await.unwrap() else {
		panic!("nobody else holds the address")
	};
	let snapshot = Snapshot {
		gmbs: vec![Managed {
			id: 1,
			gmail_id: 1,
			gmail: "ops@gmail.com".into(),
			owner: TEST.parse().unwrap(),
			removed: false,
			enabled: true,
			place_id: PLACE.into(),
			state: OnGoogle::Verified,
			country: Some(Country::US),
			name: "GBP 1".into(),
			address: None,
		}],
		allowances: Default::default(),
		charges_through: 0,
	};
	archive.apply_snapshot(&snapshot).await.unwrap();
	let dev = Dev::new(test_user());
	let mfe = tempfile::tempdir().unwrap();
	let app = router(
		AppState::new(archive, dev.verifier(), Arc::new(Signals::default()), HttpConfig::default()),
		Some(mfe.path()),
		Some(dev),
	);
	let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
	let base = format!("http://{}", listener.local_addr().unwrap());
	let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

	let nobody = Client::ambient(reqwest::Client::new(), &base).unwrap();
	assert_eq!(nobody.my_overview().await.unwrap()[0].gmail.gmail, "ops@gmail.com");
	assert_eq!(nobody.me().await.unwrap().email, "test@localhost");
	assert_eq!(nobody.list_targets().await.unwrap_err().status(), Some(StatusCode::FORBIDDEN), "a member, not the operator");
	for view in ["/", "/gmbs/1", "/gmails/1", "/settings"] {
		let page = reqwest::get(format!("{base}{view}")).await.unwrap();
		assert_eq!(page.status(), StatusCode::OK, "{view} is the dashboard's page");
		assert!(page.text().await.unwrap().contains("mfe-review-archive-dashboard"));
	}
	for nowhere in ["/gmbs", "/gmbs/1/tracks/2", "/act-as", "/members/3"] {
		assert_eq!(reqwest::get(format!("{base}{nowhere}")).await.unwrap().status(), StatusCode::NOT_FOUND, "{nowhere} is no view");
	}
	assert_eq!(
		reqwest::get(format!("{base}/dashboards")).await.unwrap().status(),
		StatusCode::UNAUTHORIZED,
		"a dev member is no conductor"
	);
	server.abort();
}

/// `/dashboards` is every dashboard the page frames, to the conductor alone, each querying the
/// conductor's `review_archive` datasource, and naming no variable it does not declare.
#[tokio::test]
async fn the_conductor_alone_is_served_every_dashboard() {
	let e = env().await;
	let url = format!("{}/dashboards", e.base);
	let get = async |token: Option<String>, etag: Option<&str>| {
		let mut r = reqwest::Client::new().get(&url);
		if let Some(t) = token {
			r = r.header(sa_auth::HEADER, t);
		}
		if let Some(t) = etag {
			r = r.header("if-none-match", t);
		}
		r.send().await.unwrap()
	};
	let conductor = || {
		Some(e.signer.sign(&sa_auth::Assertion {
			aud: sa_auth::Service::ReviewArchive,
			principal: sa_auth::Principal::Conductor,
			method: "GET".into(),
			path: "/dashboards".into(),
			exp: alive(),
		}))
	};

	assert_eq!(get(None, None).await.status(), StatusCode::UNAUTHORIZED);
	assert_eq!(
		get(Some(sign(&e.signer, &operator(), "GET", "/dashboards", alive())), None).await.status(),
		StatusCode::UNAUTHORIZED,
		"a user is no conductor"
	);

	let served = get(conductor(), None).await;
	assert_eq!(served.status(), StatusCode::OK);
	let etag = served.headers()["etag"].to_str().unwrap().to_owned();
	assert!(etag.starts_with('"'), "a strong tag: {etag}");
	let served: Vec<serde_json::Value> = served.json().await.unwrap();
	let uid = |d: &serde_json::Value| d["uid"].as_str().expect("the conductor files a dashboard by its uid").to_owned();
	let mut uids: Vec<String> = served.iter().map(uid).collect();
	uids.sort();
	assert_eq!(uids, [review_archive::core::dashboards::LOCATION, review_archive::core::dashboards::OVERVIEW]);
	for d in &served {
		let declared: Vec<&str> = d["templating"]["list"].as_array().unwrap().iter().map(|v| v["name"].as_str().unwrap()).collect();
		let text = d.to_string();
		for named in text.split("${").skip(1) {
			let name = named.split(['}', ':']).next().unwrap();
			assert!(name.starts_with("__") || declared.contains(&name), "{}: ${{{name}}} is no variable of its", uid(d));
		}
	}

	fn infinity_uids(v: &serde_json::Value, uids: &mut Vec<String>) {
		match v {
			serde_json::Value::Object(o) => {
				if let Some(ds) = o.get("datasource")
					&& ds["type"] == "yesoreyeram-infinity-datasource"
				{
					uids.push(ds["uid"].as_str().unwrap().to_owned());
				}
				o.values().for_each(|v| infinity_uids(v, uids));
			}
			serde_json::Value::Array(a) => a.iter().for_each(|v| infinity_uids(v, uids)),
			_ => {}
		}
	}
	for d in &served {
		let mut uids = vec![];
		infinity_uids(d, &mut uids);
		assert!(!uids.is_empty(), "{} queries the API", uid(d));
		assert!(uids.iter().all(|u| u == "review_archive"), "{}: {uids:?}", uid(d));
	}

	let again = get(conductor(), Some(&etag)).await;
	assert_eq!(again.status(), StatusCode::NOT_MODIFIED);
	assert_eq!(get(None, Some(&etag)).await.status(), StatusCode::UNAUTHORIZED, "the tag tells no one else anything");
	e.server.abort();
}

/// `/openapi.json` is the conductor's to pull, conditionally, as it pulls `/dashboards`; a person
/// signed in reads it too.
#[tokio::test]
async fn the_conductor_pulls_the_document_and_a_member_may_read_it() {
	let e = env().await;
	let url = format!("{}/openapi.json", e.base);
	let get = async |token: Option<String>, etag: Option<&str>| {
		let mut r = reqwest::Client::new().get(&url);
		if let Some(t) = token {
			r = r.header(sa_auth::HEADER, t);
		}
		if let Some(t) = etag {
			r = r.header("if-none-match", t);
		}
		r.send().await.unwrap()
	};
	let conductor = || {
		Some(e.signer.sign(&sa_auth::Assertion {
			aud: sa_auth::Service::ReviewArchive,
			principal: sa_auth::Principal::Conductor,
			method: "GET".into(),
			path: "/openapi.json".into(),
			exp: alive(),
		}))
	};

	assert_eq!(get(None, None).await.status(), StatusCode::UNAUTHORIZED);
	let served = get(conductor(), None).await;
	assert_eq!(served.status(), StatusCode::OK);
	let etag = served.headers()["etag"].to_str().unwrap().to_owned();
	assert!(etag.starts_with('"'), "a strong tag: {etag}");
	let doc: serde_json::Value = served.json().await.unwrap();
	assert_eq!(doc["servers"][0]["url"], "/", "the conductor finds its forward by the base");
	let scan = &doc["paths"]["/me/gmbs/{gmb}/tracks/{target}/scan"]["post"];
	assert_eq!(scan["operationId"], "scan_track");
	assert_eq!(scan["x-spends"], serde_json::json!(["walk.open", "walk.reviews", "walk.sort", "walk.sort_retry", "walk.step"]));
	assert_eq!(doc["paths"]["/targets"]["get"]["x-permission"], sa_auth::Archive::Operate.as_str());
	assert!(doc["paths"].get("/api/conductor/charges").is_none(), "the conductor's own calls are no operation");

	assert_eq!(get(conductor(), Some(&etag)).await.status(), StatusCode::NOT_MODIFIED);
	let member = get(Some(sign(&e.signer, &Who::member(ALICE), "GET", "/openapi.json", alive())), None).await;
	assert_eq!(member.status(), StatusCode::OK);
	e.server.abort();
}

/// Two builds of the bundle share their file names and, from the nix store, their mtime: what a
/// browser or the edge kept from the first must not pass for the second.
#[tokio::test]
async fn a_new_bundle_is_never_answered_from_an_old_ones_cache() {
	let mfe = tempfile::tempdir().unwrap();
	let glue = mfe.path().join("review_archive_web.js");
	let build = |body: &str| {
		std::fs::write(&glue, body).unwrap();
		std::fs::File::options()
			.write(true)
			.open(&glue)
			.unwrap()
			.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1))
			.unwrap();
	};
	let serve = || async {
		let dir = tempfile::tempdir().unwrap();
		let archive = Archive::open(Config {
			data_dir: Some(dir.path().to_owned()),
			..Config::default()
		})
		.await
		.unwrap();
		let dev = Dev::new(test_user());
		let app = router(
			AppState::new(archive, dev.verifier(), Arc::new(Signals::default()), HttpConfig::default()),
			Some(mfe.path()),
			Some(dev),
		);
		let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
		let base = format!("http://{}", listener.local_addr().unwrap());
		(dir, base, tokio::spawn(async move { axum::serve(listener, app).await.unwrap() }))
	};
	let http = reqwest::Client::new();

	build("first");
	let (_d1, base, server) = serve().await;
	let first = http.get(format!("{base}/mfe/review_archive_web.js")).send().await.unwrap();
	let cache_control = first.headers().get("cache-control").map(|v| v.to_str().unwrap().to_owned());
	assert_eq!(cache_control.as_deref(), Some("no-cache"), "kept only as long as it is asked about again");
	let validators: Vec<(String, String)> = ["etag", "last-modified"]
		.into_iter()
		.filter_map(|h| first.headers().get(h).map(|v| (h.to_owned(), v.to_str().unwrap().to_owned())))
		.collect();
	assert_eq!(first.text().await.unwrap(), "first");
	let again = validators.iter().fold(http.get(format!("{base}/mfe/review_archive_web.js")), |r, (h, v)| match h.as_str() {
		"etag" => r.header("if-none-match", v),
		_ => r.header("if-modified-since", v),
	});
	assert_eq!(again.send().await.unwrap().status(), StatusCode::NOT_MODIFIED, "the same build is not sent twice");
	server.abort();

	build("second");
	let (_d2, base, server) = serve().await;
	let revalidated = validators
		.iter()
		.fold(http.get(format!("{base}/mfe/review_archive_web.js")), |r, (h, v)| match h.as_str() {
			"etag" => r.header("if-none-match", v),
			_ => r.header("if-modified-since", v),
		})
		.send()
		.await
		.unwrap();
	assert_eq!(revalidated.status(), StatusCode::OK);
	assert_eq!(revalidated.text().await.unwrap(), "second");
	server.abort();
}

/// Two members on one place share its target and its scans; each sees only their own
/// gmails, boards and screenshots, and the operator sees every screenshot.
#[tokio::test]
async fn members_share_places_but_see_only_their_own() {
	let e = env().await;
	let (alice, bob) = (e.member(ALICE), e.member(BOB));
	let a = e.gmb(ALICE, "ops.paris@gmail.com", PLACE).await;
	let b = e.gmb(BOB, "bob@gmail.com", PLACE).await;

	let t = track_of(&alice, a).await;
	assert_eq!(track_of(&bob, b).await.id, t.id, "one place, one target");
	assert_eq!(e.client.list_targets().await.unwrap().len(), 1);

	// the overview counts screenshots by when they were taken: one today, one a fortnight ago
	let taken = |id: &str, days_ago: i64| {
		let mut o = captured(id);
		o.capture.as_mut().unwrap().captured_at = Timestamp::now() - jiff::SignedDuration::from_hours(24 * days_ago);
		o
	};
	let replied = Observed {
		reply: Some("Thanks".into()),
		rating: Some(3),
		published_est: Some(Timestamp::now() - jiff::SignedDuration::from_hours(24 * 3)),
		..review("r3")
	};
	record(&e, t.id, vec![taken("r1", 0), taken("r2", 14), replied]).await;
	let overview = alice.my_overview().await.unwrap();
	assert_eq!(overview.len(), 1);
	let loc = first(&overview);
	assert_eq!(
		(
			loc.target.id, loc.snapshots_7d, loc.snapshots_30d, loc.new_7d, loc.live, loc.responded, loc.non_five_star, loc.suspended, loc.removed, loc.reinstating
		),
		(t.id, 1, 2, 1, 3, 1, 1, 0, 0, 0)
	);
	assert_eq!(loc.listed, Some(3), "what the source says the place has");
	assert_eq!(loc.rating, Some(4.5));
	assert_eq!((loc.posts_7d, loc.latest_post.clone()), (0, None));

	let target = e.archive.target(review_archive::core::TargetId(t.id)).await.unwrap();
	let post = |text: &str, days_ago: i64| {
		Posted(OwnerPost {
			text: text.into(),
			published_raw: Some(format!("{days_ago} days ago")),
			published_est: Some(Timestamp::now() - jiff::SignedDuration::from_hours(24 * days_ago)),
		})
	};
	for p in [post("Closed for renovation", 12), post("Open on Sunday", 1), post("Open on Sunday", 1)] {
		e.archive.record(&p, &target).await.unwrap();
	}
	let loc = first(&alice.my_overview().await.unwrap()).clone();
	assert_eq!(loc.posts_7d, 1, "one post, seen twice, in the last week");
	assert_eq!(loc.latest_post.map(|p| p.text).as_deref(), Some("Open on Sunday"));
	assert_eq!((loc.last_run_status, loc.last_run_error), (Some(review_archive::core::dto::RunStatus::Ok), None));
	e.archive.record(&Fails, &target).await.unwrap();
	let loc = first(&alice.my_overview().await.unwrap()).clone();
	assert_eq!(
		(loc.last_run_status, loc.last_run_error.as_deref()),
		(Some(review_archive::core::dto::RunStatus::Failed), Some("the page did not load")),
		"the card says why"
	);

	let board = alice.track_board(a, t.id).await.unwrap();
	let url = board
		.snapshotted
		.iter()
		.find_map(|c| c.review.capture_sha256.as_ref())
		.map(|sha| format!("{sha}.webp"))
		.expect("r1 was captured");
	assert_eq!(&alice.capture_webp(&url).await.unwrap()[8..12], b"WEBP");
	assert!(e.client.capture_webp(&url).await.is_ok(), "the operator sees everything");
	assert_eq!(bob.track_board(a, t.id).await.unwrap_err().status(), Some(StatusCode::NOT_FOUND));

	let favorite = |on| TrackPatch {
		favorite: Some(on),
		..Default::default()
	};
	alice.patch_track(a, t.id, &favorite(true)).await.unwrap();
	let loc = first(&alice.my_overview().await.unwrap()).clone();
	assert!(loc.favorite, "a favorite leaves the switch as it was");
	assert!(loc.enabled, "a favorite leaves the switch as it was");
	assert!(!first(&bob.my_overview().await.unwrap()).favorite, "alice's favorite is not bob's");
	assert_eq!(bob.patch_track(a, t.id, &favorite(true)).await.unwrap_err().status(), Some(StatusCode::NOT_FOUND));
	alice.patch_track(a, t.id, &favorite(false)).await.unwrap();
	assert!(!first(&alice.my_overview().await.unwrap()).favorite);

	assert_eq!(
		alice.relink_track(a, t.id).await.unwrap_err().status(),
		Some(StatusCode::BAD_REQUEST),
		"no Google account with a Places key to ask with"
	);
	assert_eq!(bob.relink_track(a, t.id).await.unwrap_err().status(), Some(StatusCode::NOT_FOUND));

	// once bob's GMB is removed, the place's screenshots are no longer his to see
	assert!(bob.capture_webp(&url).await.is_ok());
	e.remove(b).await;
	assert_eq!(bob.capture_webp(&url).await.unwrap_err().status(), Some(StatusCode::NOT_FOUND));
	assert_eq!(bob.my_overview().await.unwrap(), vec![]);
	assert_eq!(track_of(&alice, a).await.id, t.id, "alice's track stays");
	e.remove(a).await;
	assert_eq!(e.client.list_targets().await.unwrap().len(), 1, "untracked by all, the target and its archive stay");
	e.server.abort();
}

/// A gone review sits in Suspended when it gave 5 stars, in Removed otherwise; either moves to
/// Reinstating when asked, back when withdrawn — on record either way — and returns to
/// Snapshotted, with its appeal, once a scan lists it again.
#[tokio::test]
async fn a_reinstatement_is_asked_withdrawn_and_answered_by_a_scan() {
	let e = env().await;
	let alice = e.member(ALICE);
	let g = e.gmb(ALICE, "ops@gmail.com", PLACE).await;
	let t = track_of(&alice, g).await;
	let low = Observed {
		rating: Some(2),
		..review("removed")
	};
	record(&e, t.id, vec![review("kept"), review("suspended"), low.clone()]).await;
	record(&e, t.id, vec![review("kept")]).await;

	let columns = |b: &review_archive::core::dto::Board| {
		let ids = |cs: &[review_archive::core::dto::BoardCard]| cs.iter().map(|c| c.review.source_review_id.clone()).collect::<Vec<String>>();
		(ids(&b.snapshotted), ids(&b.suspended), ids(&b.removed), ids(&b.reinstating))
	};
	let counts = |l: &review_archive::core::dto::LocationSummary| (l.suspended, l.removed, l.reinstating);
	let board = alice.track_board(g, t.id).await.unwrap();
	assert_eq!(columns(&board), (vec!["kept".into()], vec!["suspended".into()], vec!["removed".into()], vec![]));
	assert_eq!(counts(first(&alice.my_overview().await.unwrap())), (1, 1, 0));
	let (kept, suspended) = (board.snapshotted[0].review.id, board.suspended[0].review.id);

	assert_eq!(
		alice.reinstate(g, kept).await.unwrap_err().status(),
		Some(StatusCode::BAD_REQUEST),
		"a listed review has nothing to appeal"
	);
	let asked = alice.reinstate(g, suspended).await.unwrap();
	assert_eq!(alice.reinstate(g, suspended).await.unwrap(), asked, "asking twice is the one appeal");
	assert_eq!(
		columns(&alice.track_board(g, t.id).await.unwrap()),
		(vec!["kept".into()], vec![], vec!["removed".into()], vec!["suspended".into()])
	);
	assert_eq!(counts(first(&alice.my_overview().await.unwrap())), (0, 1, 1));

	alice.withdraw_reinstatement(g, suspended).await.unwrap();
	assert_eq!(alice.withdraw_reinstatement(g, suspended).await.unwrap_err().status(), Some(StatusCode::NOT_FOUND));
	assert_eq!(
		columns(&alice.track_board(g, t.id).await.unwrap()),
		(vec!["kept".into()], vec!["suspended".into()], vec!["removed".into()], vec![])
	);
	alice.reinstate(g, suspended).await.unwrap();

	record(&e, t.id, vec![review("kept"), review("suspended"), low]).await;
	let board = alice.track_board(g, t.id).await.unwrap();
	assert_eq!(
		columns(&board),
		(vec!["removed".into(), "suspended".into(), "kept".into()], vec![], vec![], vec![]),
		"newest first sighting first, then newest row"
	);
	let back = board.snapshotted.iter().find(|c| c.review.id == suspended).unwrap();
	assert!(back.reinstatement.as_ref().unwrap().reinstated_at.is_some(), "the badge: reinstated after its appeal");

	use review_archive::core::dto::Happened as H;
	let events = alice.my_events(None, Some(&g.to_string())).await.unwrap();
	assert_eq!(events.next, None, "one page holds them all");
	let mut seen = events
		.events
		.iter()
		.map(|e| match &e.what {
			H::Appeared(r) => ("appeared", r.review_id.clone()),
			H::Suspended(r) => ("suspended", r.review_id.clone()),
			H::Removed(r) => ("removed", r.review_id.clone()),
			H::Returned(r) => ("returned", r.review_id.clone()),
			H::ReinstatementSet(r) => ("reinstatement_set", r.review_id.clone()),
			H::ReinstatementCleared(r) => ("reinstatement_cleared", r.review_id.clone()),
			H::ScanFailed { .. } => ("scan_failed", String::new()),
		})
		.collect::<Vec<_>>();
	seen.sort();
	let want = [
		("appeared", "kept"),
		("appeared", "removed"),
		("appeared", "suspended"),
		("reinstatement_cleared", "suspended"),
		("reinstatement_set", "suspended"),
		("reinstatement_set", "suspended"),
		("removed", "removed"),
		("returned", "removed"),
		("returned", "suspended"),
		("suspended", "suspended"),
	]
	.map(|(k, r)| (k, r.to_owned()));
	assert_eq!(seen, want, "every move of its reviews and appeals, once");
	assert!(events.events.windows(2).all(|w| w[0].at >= w[1].at), "newest first");
	assert!(events.events.iter().all(|e| e.gmb == g), "each names its GMB");
	assert_eq!(alice.my_events(None, None).await.unwrap(), events, "every GMB of hers is this one");
	assert_eq!(e.member(BOB).my_events(None, Some(&g.to_string())).await.unwrap_err().status(), Some(StatusCode::NOT_FOUND));
	assert!(e.member(BOB).my_events(None, None).await.unwrap().events.is_empty(), "never another member's");
	e.server.abort();
}

/// What sticks is told of the reviews posted since the place's first scan, of the GMBs asked for, to their owner only.
#[tokio::test]
async fn stick_rates_are_of_reviews_posted_since_the_first_scan_and_the_members_own() {
	let e = env().await;
	let (alice, bob) = (e.member(ALICE), e.member(BOB));
	let g = e.gmb(ALICE, "ops.paris@gmail.com", PLACE).await;
	let t = track_of(&alice, g).await;
	let posted = |id: &str, at: &str| Observed {
		published_raw: Some(at.to_owned()),
		published_est: Some(at.parse().unwrap()),
		..review(id)
	};
	let before = posted("backlog", "2026-01-01T00:00:00Z");
	record(&e, t.id, vec![before.clone()]).await;
	let now = review_archive::core::fmt_ts(Timestamp::now());
	let (stays, goes) = (posted("stays", &now), posted("goes", &now));
	record(&e, t.id, vec![before.clone(), stays.clone(), goes]).await;
	record(&e, t.id, vec![stays]).await;

	let all = alice.my_stick(None).await.unwrap();
	assert_eq!((all.overall.posted, all.overall.lost), (2, 1), "the backlog is not counted, gone or not");
	assert_eq!(all.gmbs.iter().map(|s| (s.gmb, s.stick.posted)).collect::<Vec<_>>(), [(g, 2)]);
	assert_eq!(alice.my_stick(Some("*")).await.unwrap(), all);
	assert_eq!(alice.my_stick(Some(&g.to_string())).await.unwrap(), all);
	assert_eq!(alice.my_stick(Some("")).await.unwrap().overall.posted, 0, "no GMB picked");
	assert_eq!(alice.my_stick(Some("paris")).await.unwrap_err().status(), Some(StatusCode::BAD_REQUEST));
	assert_eq!(bob.my_stick(Some(&g.to_string())).await.unwrap().gmbs, vec![], "not bob's");
	e.server.abort();
}

/// The conductor's map tags a GMB with what needs the operator: its suspended reviews, its
/// open appeals, and a failing latest walk; a `partial` walk still made a snapshot.
#[tokio::test]
async fn my_gmbs_tags_what_needs_the_operator() {
	let e = env().await;
	let alice = e.member(ALICE);
	let (troubled, quiet) = (e.gmb(ALICE, "a@gmail.com", PLACE).await, e.gmb(ALICE, "b@gmail.com", "ChIJN1t72QZ44kcRFxvqmsHcKbE").await);
	let t = track_of(&alice, troubled).await.id;
	let q = track_of(&alice, quiet).await.id;
	record(&e, t, vec![review("kept"), review("suspended"), review("appealed")]).await;
	record(&e, t, vec![review("kept")]).await;
	record(&e, q, vec![review("kept")]).await;
	let appealed = alice
		.track_board(troubled, t)
		.await
		.unwrap()
		.suspended
		.iter()
		.find(|c| c.review.source_review_id == "appealed")
		.unwrap()
		.review
		.id;
	alice.reinstate(troubled, appealed).await.unwrap();

	let tag = async |g| alice.my_gmbs().await.unwrap().gmbs[&g].clone();
	let ok = tag(troubled).await;
	assert_eq!((ok.suspended, ok.reinstating, ok.failing), (1, 1, false));

	let target = e.archive.target(review_archive::core::TargetId(t)).await.unwrap();
	e.archive.record(&Fails, &target).await.unwrap();
	let failed = tag(troubled).await;
	assert_eq!((failed.suspended, failed.reinstating, failed.failing), (1, 1, true));
	let nothing = tag(quiet).await;
	assert_eq!((nothing.suspended, nothing.reinstating, nothing.failing), (0, 0, false));
	e.server.abort();
}

/// A GMB's row draws its place's live reviews by day: a day no walk collected is empty, not zero.
#[tokio::test]
async fn my_gmbs_draws_live_reviews_by_collected_day() {
	let e = env().await;
	let alice = e.member(ALICE);
	let g = e.gmb(ALICE, "a@gmail.com", PLACE).await;
	let target = e.archive.target(review_archive::core::TargetId(track_of(&alice, g).await.id)).await.unwrap();
	let blobs = BlobStore::new(e.dir.path().join("blobs"));
	let walk = async |now: fn() -> Timestamp, reviews: Vec<Observed>| {
		Recorder {
			store: e.archive.store().unwrap(),
			blobs: &blobs,
			now,
			schedule: &Schedule::default(),
			walks: &Walks::default(),
		}
		.run(&Listed(reviews), &target)
		.await
		.unwrap();
	};
	walk(|| Timestamp::now() - SignedDuration::from_hours(72), vec![review("a"), review("b"), review("c")]).await;
	walk(|| Timestamp::now() - SignedDuration::from_hours(24), vec![review("a"), review("b")]).await;
	walk(Timestamp::now, vec![review("a"), review("b"), review("d")]).await;

	let days = alice.my_gmbs().await.unwrap().gmbs[&g].live_30d.clone();
	assert_eq!(days.len(), 30, "today last");
	let collected: Vec<_> = days.iter().enumerate().filter_map(|(i, d)| d.map(|d| (i, d.live, d.lost))).collect();
	assert_eq!(collected, vec![(26, 3, 0), (28, 2, 1), (29, 3, 0)]);
	e.server.abort();
}

/// A place is scanned while any track of it is on; turning tracks off is the member's own and
/// leaves the shared target as it was.
#[tokio::test]
async fn a_place_is_scanned_while_anyone_has_it_on() {
	let e = env().await;
	let (alice, bob) = (e.member(ALICE), e.member(BOB));
	let (a, b) = (e.gmb(ALICE, "a@gmail.com", PLACE).await, e.gmb(BOB, "b@gmail.com", PLACE).await);
	let t = track_of(&alice, a).await.id;
	let untracked = e
		.client
		.add_target(&NewTarget {
			place: Some(PLACE.into()),
			lang: Some("de".into()),
			..Default::default()
		})
		.await
		.unwrap()
		.id;
	let scanned = async || {
		let due = e.archive.due(Timestamp::now()).await.unwrap().into_iter().map(|t| t.id.0).collect::<Vec<_>>();
		let next = e.client.get_target(t).await.unwrap().next_scan_at.is_some();
		assert_eq!(due.contains(&t), next, "the schedule and the target's detail agree");
		assert!(due.contains(&untracked), "a target no one tracks keeps its own flag");
		next
	};
	assert!(scanned().await);
	let overview = alice.my_overview().await.unwrap();
	assert!(first(&overview).enabled, "on by default");

	let switch = |on| TrackPatch {
		enabled: Some(on),
		..Default::default()
	};
	alice.patch_track(a, t, &switch(false)).await.unwrap();
	assert!(!first(&alice.my_overview().await.unwrap()).enabled);
	assert!(scanned().await, "bob still has it on");
	bob.patch_track(b, t, &switch(false)).await.unwrap();
	assert!(!scanned().await, "nobody has it on");
	assert!(e.client.get_target(t).await.unwrap().target.enabled, "the shared target is untouched");

	assert_eq!(
		bob.patch_track(a, t, &switch(true)).await.unwrap_err().status(),
		Some(StatusCode::NOT_FOUND),
		"alice's GMB is not bob's"
	);
	bob.patch_track(b, t, &switch(true)).await.unwrap();
	assert!(scanned().await);
	e.server.abort();
}

/// A member's interval is every place they pay for; a place two members pay for is scanned as
/// often as the more eager wants, and by the service's default where one never chose. The
/// place's own interval is for when nobody pays.
#[tokio::test]
async fn a_members_interval_schedules_every_place_they_pay_for() {
	let e = env().await;
	let (alice, bob) = (e.member(ALICE), e.member(BOB));
	let (a, b) = (e.gmb(ALICE, "alice@gmail.com", PLACE).await, e.gmb(BOB, "bob@gmail.com", PLACE).await);
	let t = track_of(&alice, a).await;
	let scheduled = async || e.client.get_target(t.id).await.unwrap().target.interval_secs;
	let every = |interval: &str| SettingsPatch { interval: Some(interval.into()) };
	let day = 86_400;
	let interval = |chosen| Settings {
		interval_secs: Setting { chosen, default: day },
	};
	assert_eq!(alice.my_settings().await.unwrap(), interval(None));
	e.client
		.patch_target(
			t.id,
			&TargetPatch {
				interval: Some("12h".into()),
				..Default::default()
			},
		)
		.await
		.unwrap();
	assert_eq!(scheduled().await, day, "paid for, the place's own interval is not what it goes by");

	assert_eq!(alice.patch_my_settings(&every("6h")).await.unwrap(), interval(Some(6 * 3600)));
	bob.patch_my_settings(&every("2d")).await.unwrap();
	assert_eq!(scheduled().await, 6 * 3600);
	assert_eq!(first(&bob.my_overview().await.unwrap()).target.interval_secs, 6 * 3600, "the place is shared");
	assert_eq!(alice.patch_my_settings(&SettingsPatch::default()).await.unwrap(), interval(Some(6 * 3600)), "absent stays");

	let switch = |on| TrackPatch {
		enabled: Some(on),
		..Default::default()
	};
	alice.patch_track(a, t.id, &switch(false)).await.unwrap();
	assert_eq!(scheduled().await, 2 * day, "alice pays for nothing while her track is off");
	alice.patch_track(a, t.id, &switch(true)).await.unwrap();

	assert_eq!(alice.reset_my_settings().await.unwrap(), interval(None));
	assert_eq!(scheduled().await, day, "alice is back on the default, sooner than bob's");
	e.remove(a).await;
	e.remove(b).await;
	assert_eq!(scheduled().await, 12 * 3600, "nobody pays: the place's own");

	assert_eq!(
		alice.patch_my_settings(&every("1m")).await.unwrap_err().status(),
		Some(StatusCode::BAD_REQUEST),
		"below schedule.min_interval"
	);
	e.server.abort();
}

/// A GET of the conductor's own, signed as the conductor.
async fn as_conductor(e: &Env, path_and_query: &str) -> reqwest::Response {
	let path = path_and_query.split('?').next().unwrap();
	let token = e.signer.sign(&sa_auth::Assertion {
		aud: sa_auth::Service::ReviewArchive,
		principal: sa_auth::Principal::Conductor,
		method: "GET".into(),
		path: path.into(),
		exp: alive(),
	});
	reqwest::Client::new()
		.get(format!("{}{path_and_query}", e.base))
		.header(sa_auth::HEADER, token)
		.send()
		.await
		.unwrap()
}

/// A page of the Alerts feed; every note in it valid for the archive's feed.
async fn notes(e: &Env, after: i64, limit: u32) -> sa_alerts::NotePage {
	let page: sa_alerts::NotePage = as_conductor(e, &format!("/api/conductor/notifications?after={after}&limit={limit}")).await.json().await.unwrap();
	for n in &page.notes {
		n.check(sa_auth::Service::ReviewArchive).unwrap();
	}
	page
}

/// A review of a tracked place is in the conductor's review feed each time it appears, goes and
/// comes back, the first scan included.
#[tokio::test]
async fn the_conductor_pulls_each_appearance_of_a_review() {
	let e = env().await;
	let alice = e.member(ALICE);
	let a = e.gmb(ALICE, "a@gmail.com", PLACE).await;
	let t = track_of(&alice, a).await.id;
	let page = |after: i64, limit: u32| {
		let e = &e;
		async move {
			as_conductor(e, &format!("{}?after={after}&limit={limit}", sa_wire::feeds::REVIEWS))
				.await
				.json::<sa_wire::feeds::ReviewPage>()
				.await
				.unwrap()
		}
	};

	record(&e, t, vec![review("r1"), review("r2")]).await;
	record(&e, t, vec![review("r2")]).await;
	record(&e, t, vec![review("r1"), review("r2")]).await;

	let first = page(0, 2).await;
	let rest = page(first.next, 500).await;
	let past = page(rest.next, 500).await;
	assert_eq!((past.reviews, past.next), (vec![], rest.next), "nothing past the last, and the cursor stays");
	let all: Vec<_> = first.reviews.into_iter().chain(rest.reviews).collect();
	assert!(all.windows(2).all(|w| w[0].seq < w[1].seq), "{all:?}");
	let summary: Vec<(&str, i64, u8, bool)> = all.iter().map(|r| (r.review_id.as_str(), r.gmb_id, r.rating, r.gone_at.is_some())).collect();
	assert_eq!(summary, [("r1", a, 5, false), ("r2", a, 5, false), ("r1", a, 5, true), ("r1", a, 5, false)]);
	assert_eq!(all[3].first_seen, all[0].first_seen, "back, it is the review first seen then");
	e.server.abort();
}

/// Each walk that read a tracked place's overview is in the conductor's profile feed, with its header and the page's language;
/// a walk that read none is not.
#[tokio::test]
async fn the_conductor_pulls_each_walk_of_a_place() {
	let e = env().await;
	let alice = e.member(ALICE);
	let a = e.gmb(ALICE, "a@gmail.com", PLACE).await;
	let t = e.archive.target(review_archive::core::TargetId(track_of(&alice, a).await.id)).await.unwrap();
	let header = |name: &str| sa_wire::feeds::Header {
		name: name.into(),
		category: Some("Plumber".into()),
		address: None,
		phone: Some("+1 647-699-5044".into()),
		website: None,
		hours: vec!["Monday, Open 24 hours".into()],
		closed: None,
	};
	e.archive.record(&Headed(header("Dupont")), &t).await.unwrap();
	record(&e, t.id.0, vec![review("r1")]).await;
	e.archive.record(&Headed(header("Dupont - Lyon")), &t).await.unwrap();

	let page: sa_wire::feeds::ProfilePage = as_conductor(&e, &format!("{}?after=0&limit=500", sa_wire::feeds::PROFILES)).await.json().await.unwrap();
	let seen: Vec<(i64, &str, Option<&str>)> = page.profiles.iter().map(|p| (p.gmb_id, p.lang.as_str(), p.header.as_ref().map(|h| h.name.as_str()))).collect();
	assert_eq!(seen, [(a, t.lang.as_str(), Some("Dupont")), (a, t.lang.as_str(), Some("Dupont - Lyon"))]);
	assert_eq!(page.profiles[1].header, Some(header("Dupont - Lyon")));
	assert_eq!(page.next, page.profiles[1].seq);
	e.server.abort();
}

/// The conductor reads a GMB's reviews gone now, newest gone first, each with its open appeal; a listed one is none of them.
#[tokio::test]
async fn the_conductor_reads_what_is_gone_from_a_gmb() {
	let e = env().await;
	let alice = e.member(ALICE);
	let g = e.gmb(ALICE, "a@gmail.com", PLACE).await;
	let t = track_of(&alice, g).await.id;
	let path = sa_wire::feeds::GONE.replace("{gmb}", &g.to_string());
	let gone = async || as_conductor(&e, &path).await.json::<Vec<sa_wire::feeds::GoneReview>>().await.unwrap();
	let target = e.archive.target(review_archive::core::TargetId(t)).await.unwrap();
	let blobs = BlobStore::new(e.dir.path().join("blobs"));
	let walk = async |now: fn() -> Timestamp, reviews: Vec<Observed>| {
		Recorder {
			store: e.archive.store().unwrap(),
			blobs: &blobs,
			now,
			schedule: &Schedule::default(),
			walks: &Walks::default(),
		}
		.run(&Listed(reviews), &target)
		.await
		.unwrap();
	};
	let asked = Observed {
		author_url: Some("https://www.google.com/maps/contrib/1".into()),
		published_raw: Some("a week ago".into()),
		published_est: Some("2026-08-25T00:00:00Z".parse().unwrap()),
		reply: Some("Thank you".into()),
		..captured("asked")
	};
	let bare = Observed {
		rating: None,
		text: None,
		..review("bare")
	};
	walk(|| "2026-09-01T00:00:00Z".parse().unwrap(), vec![asked.clone(), bare, review("kept")]).await;
	assert_eq!(gone().await, []);
	walk(|| "2026-09-02T00:00:00Z".parse().unwrap(), vec![asked.clone(), review("kept")]).await;
	walk(|| "2026-09-03T00:00:00Z".parse().unwrap(), vec![review("kept")]).await;
	let id = alice.track_board(g, t).await.unwrap().suspended[0].review.id;
	alice.reinstate(g, id).await.unwrap();
	alice.withdraw_reinstatement(g, id).await.unwrap();
	assert_eq!(gone().await[0].reinstatement_requested_at, None, "a withdrawn request is not open");
	let requested_at = alice.reinstate(g, id).await.unwrap().requested_at.parse().unwrap();

	let first_seen = "2026-09-01T00:00:00Z".parse().unwrap();
	assert_eq!(
		gone().await,
		[
			sa_wire::feeds::GoneReview {
				review_id: "asked".into(),
				author: "author asked".into(),
				author_url: asked.author_url.clone(),
				rating: Some(5),
				text: asked.text.clone(),
				published_raw: asked.published_raw.clone(),
				published_est: asked.published_est,
				first_seen,
				gone_at: "2026-09-03T00:00:00Z".parse().unwrap(),
				captured: true,
				replied: true,
				reinstatement_requested_at: Some(requested_at),
			},
			sa_wire::feeds::GoneReview {
				review_id: "bare".into(),
				author: "author bare".into(),
				author_url: None,
				rating: None,
				text: None,
				published_raw: None,
				published_est: None,
				first_seen,
				gone_at: "2026-09-02T00:00:00Z".parse().unwrap(),
				captured: false,
				replied: false,
				reinstatement_requested_at: None,
			},
		]
	);

	for who in [Who::member(ALICE), operator()] {
		let refused = http_as(&who).get(format!("{}{path}", e.base)).send().await.unwrap();
		assert_eq!(refused.status(), StatusCode::UNAUTHORIZED, "{} is no conductor", who.sub);
	}
	e.remove(g).await;
	assert_eq!(as_conductor(&e, &path).await.status(), StatusCode::NOT_FOUND, "no track is a removed GMB's");
	e.server.abort();
}

/// The conductor pulls a note per event on a place a live track names, with those tracks'
/// GMBs. A place's first scan is the archive's start: it tells owners of nothing new, while
/// hooks still get every event. A removed review's note shows its capture, as PNG, which only
/// the conductor fetches.
#[tokio::test]
async fn the_conductor_pulls_alerts_on_tracked_places() {
	let e = env().await;
	let (alice, bob, carol) = (e.member(ALICE), e.member(BOB), e.member(CAROL));
	let a = e.gmb(ALICE, "a@gmail.com", PLACE).await;
	let b = e.gmb(BOB, "b@gmail.com", PLACE).await;
	let c = e.gmb(CAROL, "c@gmail.com", "ChIJelsewhereelsewhere").await;
	let t = track_of(&alice, a).await.id;
	let off = TrackPatch {
		enabled: Some(false),
		..Default::default()
	};
	bob.patch_track(b, t, &off).await.unwrap();
	let other = track_of(&carol, c).await.id;
	let hook = e
		.client
		.add_webhook(&NewWebhook {
			url: "http://127.0.0.1:9/hook".into(),
			events: vec![Event::ReviewNew, Event::ReviewGone],
			secret: "0123456789abcdef".into(),
		})
		.await
		.unwrap();

	record(&e, t, vec![captured("r1"), review("r2")]).await;
	assert_eq!(notes(&e, 0, 500).await, sa_alerts::NotePage { notes: vec![], next: 0 }, "the first scan is the baseline");
	record(&e, t, vec![review("r2"), review("r3")]).await;
	let target = e.archive.target(review_archive::core::TargetId(other)).await.unwrap();
	e.archive.record(&Fails, &target).await.unwrap();

	let first = notes(&e, 0, 2).await;
	let rest = notes(&e, first.next, 500).await;
	let past = notes(&e, rest.next, 500).await;
	assert_eq!((past.notes, past.next), (vec![], rest.next), "nothing past the last, and the cursor stays");
	let all: Vec<sa_alerts::Note> = first.notes.into_iter().chain(rest.notes).collect();
	let summary: Vec<(sa_alerts::Rule, Vec<i64>, bool)> = all.iter().map(|n| (n.rule, n.gmbs.clone(), n.photo.is_some())).collect();
	assert_eq!(
		summary,
		[
			(sa_alerts::Rule::ReviewNew, vec![a], false),
			(sa_alerts::Rule::ReviewGone, vec![a], true),
			(sa_alerts::Rule::ScanFailed, vec![c], false),
		],
		"bob's track is off, so his GMB hears nothing"
	);
	assert!(all.iter().all(|n| n.link == Some(format!("/?gmb={}&tab=reviews", n.gmbs[0])) && n.tier.is_none()));
	let gone = &all[1];
	assert!(gone.text[sa_alerts::Locale::En].text.starts_with("Review removed · "), "{:?}", gone.text);
	assert!(gone.text[sa_alerts::Locale::Ru].text.starts_with("Отзыв удалён · "), "{:?}", gone.text);
	assert!(gone.text.iter().all(|text| text.text.contains("author r1")), "{:?}", gone.text);
	assert_eq!(
		e.archive.store().unwrap().delivery_counts(hook.id).await.unwrap(),
		(4, 0, 0),
		"the hook gets the baseline's new reviews too"
	);

	let photo = gone.photo.as_deref().unwrap();
	let png = as_conductor(&e, photo).await;
	assert_eq!(png.status(), StatusCode::OK);
	assert_eq!(png.headers()["content-type"], "image/png");
	assert!(png.bytes().await.unwrap().starts_with(b"\x89PNG\r\n\x1a\n"));
	for who in [Who::member(ALICE), operator()] {
		let refused = http_as(&who).get(format!("{}{photo}", e.base)).send().await.unwrap();
		assert_eq!(refused.status(), StatusCode::UNAUTHORIZED, "{} is no conductor", who.sub);
	}
	let unknown = as_conductor(&e, &format!("/api/conductor/captures/{}.png", "0".repeat(64))).await;
	assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
	assert_eq!(as_conductor(&e, "/api/conductor/notifications?after=0&limit=0").await.status(), StatusCode::BAD_REQUEST);
	e.server.abort();
}

/// Few stars are important as they come, and as an edit takes them; not as an edit leaves them.
#[tokio::test]
async fn low_stars_are_important() {
	let e = env().await;
	let alice = e.member(ALICE);
	let a = e.gmb(ALICE, "a@gmail.com", PLACE).await;
	let t = track_of(&alice, a).await.id;
	let stars = |id: &str, rating, text: &str| Observed {
		rating: Some(rating),
		text: Some(text.into()),
		..review(id)
	};
	record(&e, t, vec![review("r1")]).await;
	record(&e, t, vec![stars("r1", 4, "ok"), stars("r2", 3, "meh"), stars("r3", 4, "ok")]).await;
	record(&e, t, vec![stars("r1", 1, "bad"), stars("r2", 3, "still meh"), stars("r3", 4, "ok")]).await;
	let mut got: Vec<(String, Option<sa_alerts::Tier>)> = notes(&e, 0, 500)
		.await
		.notes
		.iter()
		.map(|n| (n.text[sa_alerts::Locale::En].text.lines().skip(1).collect::<Vec<_>>().join(" "), n.tier))
		.collect();
	got[..3].sort_by(|a, b| a.0.cmp(&b.0));
	got[3..].sort_by(|a, b| a.0.cmp(&b.0));
	let important = Some(sa_alerts::Tier::Important);
	assert_eq!(
		got,
		[
			("★★★ author r2 meh".to_owned(), important),
			("★★★★ author r1 ok".to_owned(), None),
			("★★★★ author r3 ok".to_owned(), None),
			("★ author r1 bad".to_owned(), important),
			("★★★ author r2 still meh".to_owned(), None),
		]
	);
	e.server.abort();
}

/// `PUT /api/conductor/gmbs` as the conductor sends it.
async fn put_snapshot(e: &Env, snapshot: &serde_json::Value) -> StatusCode {
	let token = e.signer.sign(&sa_auth::Assertion {
		aud: sa_auth::Service::ReviewArchive,
		principal: sa_auth::Principal::Conductor,
		method: "PUT".into(),
		path: "/api/conductor/gmbs".into(),
		exp: alive(),
	});
	reqwest::Client::new()
		.put(format!("{}/api/conductor/gmbs", e.base))
		.header(sa_auth::HEADER, token)
		.json(snapshot)
		.send()
		.await
		.unwrap()
		.status()
}

/// A placed GBP has its track from the snapshot on; it is walked only while verified, and it
/// follows its gmail to another owner.
#[tokio::test]
async fn the_snapshot_tracks_every_placed_gbp() {
	let e = env().await;
	let gbp = |id: i64, gmail_id: i64, owner: &str, state: &str, country: Option<&str>, place: &str| {
		serde_json::json!({
			"id": id, "gmail_id": gmail_id, "gmail": format!("{owner}@gmail.com"), "owner": owner,
			"removed": country.is_none(), "enabled": true, "place_id": place,
			"state": state, "country": country, "name": format!("GBP {id}"), "address": "1 rue de la Paix, Paris",
		})
	};
	let snapshot = |gbps: Vec<serde_json::Value>| serde_json::json!({"gmbs": gbps, "allowances": {ALICE: {"steps": 1000}, BOB: {"steps": 1000}}, "charges_through": 0});
	let overview = async |who: &str| -> Vec<serde_json::Value> {
		let gmails: Vec<serde_json::Value> = http_as(&Who::member(who)).get(format!("{}/me/overview", e.base)).send().await.unwrap().json().await.unwrap();
		gmails.into_iter().flat_map(|g| g["gmbs"].as_array().unwrap().clone()).collect()
	};
	let verified = gbp(1, 1, ALICE, "verified", Some("FR"), PLACE);
	let verifying = gbp(2, 1, ALICE, "verifying", Some("US"), "ChIJverifyingverifying00");
	let gone = gbp(3, 1, ALICE, "suspended", None, "ChIJremovedremovedremoved");

	let mut nameless = gbp(4, 1, ALICE, "verified", Some("FR"), "ChIJnolangnolangnolang00");
	nameless["country"] = serde_json::Value::Null;
	assert_eq!(
		put_snapshot(&e, &snapshot(vec![verified.clone(), nameless])).await,
		StatusCode::BAD_REQUEST,
		"a placed GBP has a country"
	);
	assert_eq!(put_snapshot(&e, &snapshot(vec![verified.clone(), verifying.clone(), gone.clone()])).await, StatusCode::NO_CONTENT);

	let gmbs = overview(ALICE).await;
	assert_eq!(gmbs.iter().map(|g| g["id"].as_i64().unwrap()).collect::<Vec<_>>(), [1, 2], "a removed GBP is not listed");
	let target = |g: &serde_json::Value| g["track"]["target"].clone();
	let (on, waiting) = (target(&gmbs[0]), target(&gmbs[1]));
	assert_eq!(
		(on["place_id"].as_str(), on["lang"].as_str(), on["label"].as_str()),
		(Some(PLACE), Some("fr"), Some("GBP 1")),
		"named as the snapshot says"
	);
	assert_eq!((gmbs[1]["state"].as_str(), waiting["lang"].as_str()), (Some("verifying"), Some("en")));
	let due: Vec<i64> = e.archive.due(Timestamp::now()).await.unwrap().into_iter().map(|t| t.id.0).collect();
	assert_eq!(due, [on["id"].as_i64().unwrap()], "a verifying GBP's place waits");

	let transferred = gbp(1, 2, BOB, "verified", Some("FR"), PLACE);
	assert_eq!(put_snapshot(&e, &snapshot(vec![transferred, verifying, gone])).await, StatusCode::NO_CONTENT);
	assert_eq!(overview(ALICE).await.iter().map(|g| g["id"].as_i64().unwrap()).collect::<Vec<_>>(), [2]);
	let bobs = overview(BOB).await;
	assert_eq!(target(&bobs[0]), on, "the track goes with the GBP");
	e.server.abort();
}
