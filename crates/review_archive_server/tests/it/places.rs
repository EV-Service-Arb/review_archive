//! Places, asked on the key the conductor hands a call: the archive holds none, tells what it
//! bought on it, and answers Google's refusal of it as Google said it, for the conductor to read.

use std::{
	sync::{Arc, Mutex},
	time::Duration,
};

use axum::{
	Json, Router,
	extract::{Path, State},
	http::{HeaderMap, StatusCode},
	response::{IntoResponse, Response},
	routing::get,
};
use review_archive::{
	Archive,
	config::Config,
	store::people::{Claim, Seen},
};
use sa_core::prices::{KEY_HEADER, SPENT_HEADER};
use serde_json::{Value, json};

const OWNER: &str = "00000000-0000-0000-0000-00000000000b";
const PLACE: &str = "ChIJrelinkedtest00000000";
const MOVED: &str = "ChIJrelinkedtestmoved000";
const SPENT: &str = "a-spent-key";

/// Places: every key it was asked with; a spent one refused as Google refuses it.
async fn places() -> (String, Arc<Mutex<Vec<String>>>) {
	async fn details(State(seen): State<Arc<Mutex<Vec<String>>>>, headers: HeaderMap, Path(_): Path<String>) -> Response {
		let key = headers["x-goog-api-key"].to_str().unwrap().to_owned();
		seen.lock().unwrap().push(key.clone());
		if key == SPENT {
			let refusal = json!({"error": {"code": 429, "status": "RESOURCE_EXHAUSTED", "details": [{"reason": "RATE_LIMIT_EXCEEDED", "metadata": {
				"window_start_time": "1789369200", "quota_limit": "GetPlaceRequestPerDayPerProject"}}]}});
			return (StatusCode::TOO_MANY_REQUESTS, Json(refusal)).into_response();
		}
		Json(json!({ "id": MOVED, "displayName": { "text": "GBP 2" }, "formattedAddress": "Lyon" })).into_response()
	}
	let seen = Arc::<Mutex<Vec<String>>>::default();
	let app = Router::new().route("/v1/places/{id}", get(details)).with_state(seen.clone());
	let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
	let url = format!("http://{}/v1/places", listener.local_addr().unwrap());
	tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
	(url, seen)
}

#[tokio::test]
async fn a_relink_asks_places_on_the_key_handed_and_tells_what_it_bought() {
	let dir = tempfile::tempdir().unwrap();
	let data = dir.path().join("data");
	let archive = Archive::open(Config {
		data_dir: Some(data.clone()),
		..Config::default()
	})
	.await
	.unwrap();
	let seen = Seen {
		sub: OWNER,
		email: "owner@x.com",
		email_verified: true,
		name: "owner",
	};
	let Claim::Person(_) = archive.person(&seen).await.unwrap() else { panic!("a fresh archive") };
	let snapshot = super::snapshot(OWNER, 2, PLACE);
	archive.apply_snapshot(&snapshot).await.unwrap();
	let target = archive
		.targets()
		.await
		.unwrap()
		.into_iter()
		.find(|t| t.place_id == PLACE)
		.expect("the snapshot's GMB is tracked")
		.id;
	archive.close().await;

	let (api, asked) = places().await;
	let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
	let config = dir.path().join("config.toml");
	std::fs::write(&config, format!("data_dir = {data:?}\nbind = \"127.0.0.1:{port}\"\nplaces_api = {api:?}\n")).unwrap();
	let mut serve = tokio::process::Command::new(env!("CARGO_BIN_EXE_review_archive"))
		.arg("--config")
		.arg(&config)
		.args(["serve", "--dev-member", "none", "--no-login-check"])
		.env("APP_ENV", "development")
		// what a deploy from before keys were handed still sets
		.env("REVIEW_ARCHIVE_SERVER_QUERIES_CACHE", "http://conductor.invalid/api/queries_cache")
		.kill_on_drop(true)
		.spawn()
		.unwrap();
	let url = format!("http://127.0.0.1:{port}/me/gmbs/2/tracks/{}/relink", target.0);
	let relink = async |key: Option<&str>| loop {
		let mut r = reqwest::Client::new().post(&url);
		if let Some(k) = key {
			r = r.header(KEY_HEADER, k);
		}
		if let Ok(r) = r.send().await {
			let spent = r.headers().get(SPENT_HEADER).map(|s| s.to_str().unwrap().to_owned());
			break (r.status(), spent, r.json::<Value>().await.unwrap());
		}
		tokio::time::sleep(Duration::from_millis(100)).await;
	};
	let (status, spent, relinked) = tokio::select! {
		r = relink(Some("a-handed-key")) => r,
		status = serve.wait() => panic!("serve ended: {status:?}"),
		() = tokio::time::sleep(Duration::from_secs(60)) => panic!("serve never answered"),
	};
	assert_eq!(status, reqwest::StatusCode::OK, "{relinked}");
	assert_eq!(relinked["place_id"], MOVED, "as Places answered: {relinked}");
	assert_eq!(spent.as_deref(), Some(r#"{"places.details":1}"#));
	assert_eq!(*asked.lock().unwrap(), ["a-handed-key"]);

	let (status, spent, refused) = relink(Some(SPENT)).await;
	assert_eq!(status, reqwest::StatusCode::BAD_GATEWAY, "{refused}");
	assert_eq!((&refused["code"], &refused["status"]), (&json!("places_refused"), &json!(429)), "{refused}");
	assert!(
		refused["body"].as_str().unwrap().contains("RESOURCE_EXHAUSTED"),
		"Google's own body, for the conductor: {refused}"
	);
	assert_eq!(spent.as_deref(), Some("{}"), "nothing bought");

	let (status, spent, refused) = relink(None).await;
	assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "a relink asks afresh, and no key was handed: {refused}");
	assert_eq!(spent, None, "a call handed no key tells nothing of one");
	assert_eq!(asked.lock().unwrap().len(), 2, "Places asked on handed keys only");
}
