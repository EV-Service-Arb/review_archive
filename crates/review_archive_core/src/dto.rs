//! The JSON the archive speaks: what the HTTP API returns and the CLI prints. Shared by
//! the server and the client, so the two cannot drift apart.
//!
//! Timestamps are strings in [`crate::fmt_ts`]'s shape.

use std::{collections::BTreeMap, fmt};

pub use sa_wire::{
	gbp::{Allowance, Country, Managed, OnGoogle, Snapshot},
	tokens::{Charge, ChargePage},
	usage::{UsagePage, Used},
};
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use crate::{Target, TargetKind, fmt_ts};

/// The operation that serves a capture, its `file` `<sha256>.webp`: its route's path.
pub const CAPTURE: &str = "/captures/{file}";

/// The largest page of a feed.
pub const MAX_PAGE: u32 = 500;

/// A watched place.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct TargetDto {
	/// Its id in the archive.
	pub id: i64,
	/// What it is shown as: a person's label, else the place's name, else its place id.
	pub label: String,
	/// `maps` or `gbp`.
	pub kind: TargetKind,
	/// The Google place id.
	pub place_id: String,
	/// The place's address as Google last showed it.
	pub address: Option<String>,
	/// Set for `gbp` targets.
	pub gbp_account: Option<String>,
	/// Set for `gbp` targets.
	pub gbp_location: Option<String>,
	/// UI language of the Maps page.
	pub lang: String,
	/// Seconds between scans, before jitter.
	pub interval_secs: u64,
	/// Disabled targets keep their archive but are not scanned.
	pub enabled: bool,
	/// When it was added.
	pub created_at: String,
}

impl From<Target> for TargetDto {
	fn from(t: Target) -> Self {
		let label = t.to_string();
		let (gbp_account, gbp_location) = t.gbp.map(|g| (g.account, g.location)).unzip();
		Self {
			id: t.id.0,
			label,
			kind: t.kind,
			place_id: t.place_id,
			address: t.address,
			gbp_account,
			gbp_location,
			lang: t.lang,
			interval_secs: t.interval.duration().as_secs(),
			enabled: t.enabled,
			created_at: fmt_ts(t.created_at),
		}
	}
}

/// A review as archived.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct ReviewDto {
	/// Its id in the archive.
	pub id: i64,
	/// The target it belongs to.
	pub target_id: i64,
	/// The source's id for it.
	pub source_review_id: String,
	/// The reviewer's display name.
	pub author: String,
	/// The reviewer's public profile.
	pub author_url: Option<String>,
	/// 1–5 stars, as last seen.
	pub rating: Option<i64>,
	/// The text, as last seen.
	pub text: Option<String>,
	/// The owner's response, as last seen.
	pub reply: Option<String>,
	/// Photos attached.
	pub photo_count: i64,
	/// The date as the source printed it when `published_est` was made from it.
	pub published_raw: Option<String>,
	/// When it was published, estimated when first seen.
	pub published_est: Option<String>,
	/// When the archive first saw it.
	pub first_seen: String,
	/// When a scan last listed it.
	pub last_seen: String,
	/// Set while a scan that looked where it was did not list it.
	pub gone_at: Option<String>,
	/// No screenshot of it yet.
	pub capture_pending: bool,
	/// The first capture's hash, the one that shows the review as it first appeared; the first
	/// corrupted one only while no other was taken.
	pub capture_sha256: Option<String>,
	/// When that capture was taken.
	pub captured_at: Option<String>,
	/// Where the API serves that capture: `/captures/<sha256>.webp`.
	pub capture_url: Option<String>,
	/// See [`CaptureDto::corrupted`].
	pub capture_corrupted: Option<bool>,
}

/// Where the API serves a capture.
pub fn capture_url(sha256: &str) -> String {
	CAPTURE.replace("{file}", &format!("{sha256}.webp"))
}

/// One target's activity on one UTC day.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct DayStats {
	/// The target.
	pub target_id: i64,
	/// `YYYY-MM-DD`.
	pub day: String,
	/// Reviews first seen that day.
	pub new: i64,
	/// Edits seen that day.
	pub changed: i64,
	/// Reviews that went missing that day, whether or not they came back later.
	pub gone: i64,
	/// Mean rating, as first seen, of the reviews first seen that day.
	pub mean_rating: Option<f64>,
	/// Count of reviews first seen that day per star, index 0 = one star.
	pub histogram: [i64; 5],
}

/// How a scan went. Stored as its lowercase name.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, strum::AsRefStr, strum::EnumString)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "lowercase")]
pub enum RunStatus {
	/// Everything it tried worked.
	Ok,
	/// Stored what it saw, with warnings (a missed screenshot, a walk cut short).
	Partial,
	/// Nothing stored; see the error.
	Failed,
}

/// What one scan did to the archive.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct Counts {
	/// Distinct reviews listed.
	pub seen: u32,
	/// Archived for the first time.
	pub new: u32,
	/// A new version recorded.
	pub changed: u32,
	/// Newly marked gone.
	pub gone: u32,
}

/// One scan of one target, as reported.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct RunSummary {
	/// The target.
	pub target: i64,
	/// Its label.
	pub label: String,
	/// How it went.
	pub status: RunStatus,
	/// What it changed.
	#[serde(flatten)]
	pub counts: Counts,
	/// Screenshots stored.
	pub captured: u32,
	/// Whether it saw the whole list.
	pub complete: bool,
	/// The failure, or the warnings of a partial run.
	pub error: Option<String>,
}

impl fmt::Display for RunSummary {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		let status = if self.status == RunStatus::Failed { "FAILED" } else { self.status.as_ref() };
		write!(
			f,
			"#{} {:<24} {status:<8} seen {:>4}  new {:>4}  changed {:>3}  gone {:>3}  captured {:>4}{}",
			self.target,
			self.label,
			self.counts.seen,
			self.counts.new,
			self.counts.changed,
			self.counts.gone,
			self.captured,
			if self.complete { "  (whole list)" } else { "" }
		)?;
		if let Some(e) = &self.error {
			write!(f, "\n    {e}")?;
		}
		Ok(())
	}
}

/// `POST /targets`: watch a place. One of `place` and `maps_url`.
#[skip_serializing_none]
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct NewTarget {
	/// A place id (or a Maps URL; either field takes both).
	pub place: Option<String>,
	/// A Google Maps URL; resolved with the Places API when it carries no place id.
	pub maps_url: Option<String>,
	/// The place's name when unset.
	pub label: Option<String>,
	/// UI language of the Maps page, e.g. `fr`.
	pub lang: Option<String>,
	/// `6h`, `1d`, or seconds; at least an hour.
	pub interval: Option<String>,
	/// `<account>/<location>`: read reviews through the Business Profile API.
	pub gbp: Option<String>,
}

/// `PATCH /targets/{id}`: what to change; absent fields stay.
#[skip_serializing_none]
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct TargetPatch {
	/// New label.
	pub label: Option<String>,
	/// New Maps UI language.
	pub lang: Option<String>,
	/// New interval: `6h`, `1d`, or seconds.
	pub interval: Option<String>,
	/// Enable or disable scanning.
	pub enabled: Option<bool>,
}

/// A target with how it is doing.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct TargetDetail {
	/// The target.
	#[serde(flatten)]
	pub target: TargetDto,
	/// Its latest finished run.
	pub last_run: Option<RunDto>,
	/// Reviews archived.
	pub reviews: i64,
	/// Of which currently gone.
	pub gone: i64,
	/// Screenshots archived.
	pub captures: i64,
	/// When the scheduler scans it next; `null` for a disabled target.
	pub next_scan_at: Option<String>,
}

/// A run of a scan.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct RunDto {
	/// Its id.
	pub id: i64,
	/// The target scanned.
	pub target_id: i64,
	/// When it began.
	pub started_at: String,
	/// When it ended; `null` while running.
	pub finished_at: Option<String>,
	/// `null` until it ends.
	pub status: Option<RunStatus>,
	/// The failure, or the warnings of a partial run.
	pub error: Option<String>,
	/// What it changed.
	#[serde(flatten)]
	pub counts: Counts,
	/// Steps its walk took, paid or not.
	pub walked: i64,
}

/// What a job does. Stored as its lowercase name.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, strum::AsRefStr, strum::Display, strum::EnumString)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "lowercase")]
pub enum JobKind {
	/// A registered target's scan, now.
	Scan,
	/// An ad-hoc capture of a place.
	Capture,
}

/// Where a job is. Stored as its lowercase name.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, strum::AsRefStr, strum::Display, strum::EnumString)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "lowercase")]
pub enum JobStatus {
	/// Waiting for the browser.
	Queued,
	/// In the browser now.
	Running,
	/// Finished; `reviews` holds what it saw.
	Done,
	/// See `error`.
	Failed,
}

impl JobStatus {
	/// Done or failed: it will not change again.
	pub fn is_finished(self) -> bool {
		matches!(self, Self::Done | Self::Failed)
	}
}

/// `202`: the job was queued.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct JobAccepted {
	/// Poll `GET /jobs/{job_id}`.
	pub job_id: i64,
}

/// A job and, once done, what it saw.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct JobDto {
	/// Its id.
	pub id: i64,
	/// What it does.
	pub kind: JobKind,
	/// Where it is.
	pub status: JobStatus,
	/// The target it scans (for a capture, the implicit one its results are kept under).
	pub target_id: i64,
	/// When it was queued.
	pub created_at: String,
	/// When the browser took it.
	pub started_at: Option<String>,
	/// When it ended.
	pub finished_at: Option<String>,
	/// Why it failed.
	pub error: Option<String>,
	/// The run it made.
	pub run: Option<RunDto>,
	/// On `done`: the reviews the run listed, newest first, with their capture URLs — only
	/// the requested ones, for a capture of named reviews.
	pub reviews: Option<Vec<ReviewDto>>,
}

/// What an ad-hoc capture reads.
#[skip_serializing_none]
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct CaptureLimits {
	/// Cards read at most; the per-scan default when unset, `defaults.max_reviews_initial`
	/// at most.
	pub max_reviews: Option<usize>,
	/// Only these Google review ids; the walk stops once all are found.
	pub review_ids: Option<Vec<String>>,
}

/// `POST /captures`: capture a place without registering it. One of `place` and `maps_url`.
#[skip_serializing_none]
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct CaptureRequest {
	/// A place id (or a Maps URL).
	pub place: Option<String>,
	/// A Google Maps URL.
	pub maps_url: Option<String>,
	/// UI language of the Maps page.
	pub lang: Option<String>,
	/// How much to read.
	#[serde(flatten)]
	pub limits: CaptureLimits,
}

/// One version of a review's content.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct VersionDto {
	/// When this content was first seen.
	pub seen_at: String,
	/// Its hash.
	pub content_hash: String,
	/// Stars.
	pub rating: Option<i64>,
	/// Text.
	pub text: Option<String>,
	/// Owner's reply.
	pub reply: Option<String>,
}

/// A stored screenshot.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct CaptureDto {
	/// Its hash, and its name in the blob store.
	pub sha256: String,
	/// When it was taken.
	pub captured_at: String,
	/// Pixels.
	pub width: i64,
	/// Pixels.
	pub height: i64,
	/// The page it was taken on.
	pub page_url: String,
	/// What took it.
	pub scanner_version: String,
	/// The card was shot shifted, its left part cut off; `None` until the archive has looked.
	pub corrupted: Option<bool>,
	/// `/captures/<sha256>.webp`.
	pub url: String,
}

/// A review with its full history.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct ReviewDetail {
	/// The review as last seen.
	#[serde(flatten)]
	pub review: ReviewDto,
	/// Every distinct content, oldest first.
	pub versions: Vec<VersionDto>,
	/// Every screenshot, oldest first.
	pub captures: Vec<CaptureDto>,
}

/// What a webhook can subscribe to. Stored and sent (`X-Event`) under its dotted name.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize, strum::AsRefStr, strum::EnumString)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub enum Event {
	/// A review archived for the first time.
	#[serde(rename = "review.new")]
	#[strum(serialize = "review.new")]
	ReviewNew,
	/// A new version of a review.
	#[serde(rename = "review.changed")]
	#[strum(serialize = "review.changed")]
	ReviewChanged,
	/// A review no longer listed where a scan looked.
	#[serde(rename = "review.gone")]
	#[strum(serialize = "review.gone")]
	ReviewGone,
	/// A gone review listed again.
	#[serde(rename = "review.reappeared")]
	#[strum(serialize = "review.reappeared")]
	ReviewReappeared,
	/// A scan failed.
	#[serde(rename = "run.failed")]
	#[strum(serialize = "run.failed")]
	RunFailed,
}

/// `POST /webhooks`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct NewWebhook {
	/// Where deliveries are POSTed; `http` or `https`, to a host the archive allows.
	pub url: String,
	/// What to deliver.
	pub events: Vec<Event>,
	/// The HMAC-SHA256 key deliveries are signed with (`X-Signature: sha256=<hex>`); 16+
	/// characters. Never returned.
	pub secret: String,
}

/// A dock layout published as the one fresh browsers start from: `GET /layouts/{dock}`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct LayoutDto {
	/// `sm`, `md` or `xl`: the dock's width band.
	pub band: String,
	/// The dock's own layout JSON.
	pub layout: String,
}

/// `PUT /layouts/{dock}/{band}`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct NewLayout {
	/// The dock's own layout JSON.
	pub layout: String,
}

/// A webhook, without its secret.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct WebhookDto {
	/// Its id.
	pub id: i64,
	/// Where deliveries go.
	pub url: String,
	/// What it gets.
	pub events: Vec<Event>,
	/// When it was added.
	pub created_at: String,
}

/// The body of a webhook delivery.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct EventPayload {
	/// What happened.
	pub event: Event,
	/// When the archive recorded it.
	pub occurred_at: String,
	/// The target.
	pub target_id: i64,
	/// The review, for `review.*`.
	pub review: Option<ReviewDto>,
	/// The run, for `run.failed`.
	pub run: Option<RunDto>,
}

/// `GET /targets/{id}/reviews`.
#[skip_serializing_none]
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct ReviewsQuery {
	/// `YYYY-MM-DD` or RFC 3339: first seen at or after.
	pub since: Option<String>,
	/// Only gone (`true`) or only listed (`false`) reviews.
	pub gone: Option<bool>,
}

/// `GET /targets/{id}/runs`.
#[skip_serializing_none]
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct RunsQuery {
	/// At most this many, newest first (default 20, at most 500).
	pub limit: Option<u32>,
}

/// `GET /targets/{id}/export.zip`.
#[skip_serializing_none]
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct ExportQuery {
	/// `YYYY-MM-DD` or RFC 3339: reviews first seen at or after.
	pub since: Option<String>,
}

/// `POST /captures`.
#[skip_serializing_none]
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct WaitQuery {
	/// Hold the request up to this many seconds (at most 120) and answer with the finished
	/// job if it finishes by then.
	pub wait: Option<u64>,
}

/// `GET /stats`.
#[skip_serializing_none]
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct StatsQuery {
	/// One target; every target when unset.
	pub target: Option<i64>,
	/// `YYYY-MM-DD`, inclusive.
	pub from: Option<String>,
	/// `YYYY-MM-DD`, inclusive.
	pub to: Option<String>,
}

/// Day stats as CSV, one row per target and day, the histogram as `stars_1` … `stars_5`.
pub fn stats_csv(rows: &[DayStats]) -> eyre::Result<String> {
	let mut w = csv::Writer::from_writer(Vec::new());
	w.write_record(["target_id", "day", "new", "changed", "gone", "mean_rating", "stars_1", "stars_2", "stars_3", "stars_4", "stars_5"])?;
	for r in rows {
		let mut rec = vec![
			r.target_id.to_string(),
			r.day.clone(),
			r.new.to_string(),
			r.changed.to_string(),
			r.gone.to_string(),
			r.mean_rating.map(|m| format!("{m:.3}")).unwrap_or_default(),
		];
		rec.extend(r.histogram.iter().map(ToString::to_string));
		w.write_record(&rec)?;
	}
	Ok(String::from_utf8(w.into_inner()?)?)
}

/// A managing gmail: the Google manager account a member's GMBs are attached to, as the
/// conductor last told of it.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct GmailDto {
	/// The conductor's id.
	pub id: i64,
	/// The address.
	pub gmail: String,
}

/// `PATCH /me/gmbs/{gmb}/tracks/{target}`: what to change; absent fields stay.
#[skip_serializing_none]
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct TrackPatch {
	/// Switch the track on or off.
	pub enabled: Option<bool>,
	/// Mark the place a favorite of this GMB's, or unmark it.
	pub favorite: Option<bool>,
}

/// A tracked place, as the member's overview shows it.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct LocationSummary {
	/// The place.
	pub target: TargetDto,
	/// This GMB's track of it is on; it is scanned while any track of it is.
	pub enabled: bool,
	/// Marked a favorite on this GMB.
	pub favorite: bool,
	/// Reviews posted over the last 7 days, as their dates are estimated; gone ones too.
	pub new_7d: i64,
	/// Owner's posts published over the last 7 days, as their dates are estimated.
	pub posts_7d: i64,
	/// The owner's post seen most recently first.
	pub latest_post: Option<PostDto>,
	/// Screenshots taken over the last 7 days.
	pub snapshots_7d: i64,
	/// Screenshots taken over the last 30 days.
	pub snapshots_30d: i64,
	/// Reviews listed now.
	pub live: i64,
	/// Of which the owner has replied to.
	pub responded: i64,
	/// Of which rated under 5 stars, or not rated.
	pub non_five_star: i64,
	/// Reviews with a screenshot stored, gone ones too.
	pub captured: i64,
	/// Of which every screenshot is corrupted.
	pub corrupted: i64,
	/// How many reviews Google says the place has, as of the last scan that read it.
	pub listed: Option<i64>,
	/// Its star average, as Google gave it on the last scan that read it.
	pub rating: Option<f64>,
	/// Gone with 5 stars, with no open appeal under this GMB.
	pub suspended: i64,
	/// Gone with fewer stars, or none, with no open appeal under this GMB.
	pub removed: i64,
	/// Gone, with an open appeal under this GMB.
	pub reinstating: i64,
	/// When its latest finished run ended.
	pub last_run_at: Option<String>,
	/// How it went.
	pub last_run_status: Option<RunStatus>,
	/// Why it failed, or what it warned of: the first line of its `error`.
	pub last_run_error: Option<String>,
	/// Not scanned: every member tracking it is out of tokens.
	pub held: bool,
	/// A scan of it under way or waiting.
	pub scan: Option<ScanState>,
	/// Steps its latest scheduled walk took; a first screen's for a place never walked.
	pub scan_steps: i64,
}

/// A scan of a place under way or waiting.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ScanState {
	/// Waiting for the browser.
	Queued {
		/// When it was asked for.
		since: String,
		/// Jobs before it in the queue.
		ahead: i64,
	},
	/// Walking.
	Running {
		/// When it started.
		since: String,
	},
}

/// A post by a place's owner.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct PostDto {
	/// Line breaks kept.
	pub text: String,
	/// When it was posted, estimated when first seen; `null` when the page printed a date.
	pub published_est: Option<String>,
	/// When the archive first saw it.
	pub first_seen: String,
}

/// A GMB: one place a gmail manages, and the archive's track of it.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct GmbSummary {
	/// The conductor's id.
	pub id: i64,
	/// The GBP's name, at the conductor.
	pub name: String,
	/// The Google place id.
	pub place_id: String,
	/// The conductor's switch; off, its track is not walked, whatever its own switch.
	pub enabled: bool,
	/// Where the GBP is in its life; only a verified one's track is walked.
	pub state: OnGoogle,
	/// Its place as tracked here.
	pub track: LocationSummary,
}

/// A gmail and its GMBs.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct GmailOverview {
	/// The gmail.
	#[serde(flatten)]
	pub gmail: GmailDto,
	/// Its GMBs, by id.
	pub gmbs: Vec<GmbSummary>,
}

/// An appeal of a removed review.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct ReinstatementDto {
	/// When it was requested.
	pub requested_at: String,
	/// When a scan listed the review again, if one has.
	pub reinstated_at: Option<String>,
}

/// A review on a board, with this GMB's latest appeal of it that was not withdrawn.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct BoardCard {
	/// The review.
	pub review: ReviewDto,
	/// The appeal.
	pub reinstatement: Option<ReinstatementDto>,
}

/// One tracked place's reviews in three columns.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct Board {
	/// Listed now, newest first sighting first; a reinstated one carries its appeal.
	pub snapshotted: Vec<BoardCard>,
	/// Gone with 5 stars, without an open appeal, most recently gone first.
	pub suspended: Vec<BoardCard>,
	/// Gone with fewer stars, or none, without an open appeal, most recently gone first.
	pub removed: Vec<BoardCard>,
	/// Gone with an open appeal, most recently requested first.
	pub reinstating: Vec<BoardCard>,
}

/// `GET /me/events`.
#[skip_serializing_none]
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct EventsQuery {
	/// RFC 3339: what happened before it; absent, up to now.
	pub before: Option<String>,
	/// The conductor's ids of the GMBs, separated by commas, or `*`; absent, every one of the member's. Empty, none.
	pub gmbs: Option<String>,
}

/// What happened to GMBs' reviews and scans, newest first, in whole UTC days.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct GmbEvents {
	/// Newest first.
	pub events: Vec<GmbEvent>,
	/// `before` for the older days; none when these reach the first.
	pub next: Option<String>,
}

/// One thing that happened, when.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct GmbEvent {
	/// The conductor's id of the GMB it happened to.
	pub gmb: i64,
	/// When.
	pub at: String,
	/// What.
	#[serde(flatten)]
	pub what: Happened,
}

/// What a [`GmbEvent`] is.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Happened {
	/// A review was listed for the first time.
	Appeared(ReviewRef),
	/// A 5-star review went from the listing.
	Suspended(ReviewRef),
	/// A review of fewer stars went from the listing.
	Removed(ReviewRef),
	/// A gone review was listed again.
	Returned(ReviewRef),
	/// Its reinstatement was asked of Google.
	ReinstatementSet(ReviewRef),
	/// The appeal was withdrawn.
	ReinstatementCleared(ReviewRef),
	/// A scan of its place failed.
	ScanFailed {
		/// The run.
		run: i64,
		/// Why.
		error: String,
	},
}

/// The review an event is about.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct ReviewRef {
	/// Google's id.
	pub review_id: String,
	/// Its stars.
	pub rating: Option<u8>,
	/// Unknown for a move recorded before authors were kept.
	pub author: Option<String>,
}

/// `GET /me/settings`: what the member chose, each beside what they get without choosing.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct Settings {
	/// Seconds between scans of each place the member pays for; a place several pay for goes by
	/// the shortest.
	pub interval_secs: Setting<u64>,
}

/// One of [`Settings`].
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct Setting<T> {
	/// `null`: never chosen, or reset.
	pub chosen: Option<T>,
	/// The service's.
	pub default: T,
}

impl<T: Copy> Setting<T> {
	/// What applies.
	pub fn value(&self) -> T {
		self.chosen.unwrap_or(self.default)
	}
}

/// `PATCH /me/settings`: absent fields stay; `DELETE /me/settings` resets them all.
#[skip_serializing_none]
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct SettingsPatch {
	/// `6h`, `1d`, or seconds; at least `schedule.min_interval`.
	pub interval: Option<String>,
}

/// `GET /me`: who is signed in.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct Me {
	/// Their person id.
	pub id: i64,
	/// Their concierge email.
	pub email: String,
	/// Their concierge name.
	pub name: String,
	/// What they may do here: `sa:review_archive:*` permissions.
	pub permissions: Vec<String>,
}

/// `GET /me/gmbs`: the archive's tag on each of the member's GMBs, for the conductor's page.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct MyGmbs {
	/// By GMB id; removed GMBs are left out.
	pub gmbs: BTreeMap<i64, GmbReviews>,
	/// Places with a track on under a verified GMB switched on, now.
	pub places_tracked: i64,
}

/// A GMB's reviews, as [`MyGmbs`] tells them.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct GmbReviews {
	/// It is verified and switched on, and its track is on.
	pub tracked: bool,
	/// The place's star average, from its most recently walked tracked target; `null` when never walked.
	pub rating: Option<f64>,
	/// How many reviews Google lists for it, likewise.
	pub reviews: Option<i64>,
	/// 5-star reviews gone from the listing with no open appeal, over its enabled tracks: what [`LocationSummary::suspended`] counts.
	pub suspended: u32,
	/// Gone reviews with an open appeal, over its enabled tracks.
	pub reinstating: u32,
	/// An enabled track's latest finished non-ad-hoc run `failed` (a `partial` run still made a snapshot).
	pub failing: bool,
	/// The last 30 UTC days, oldest first, today last, on the target [`Self::rating`] is from;
	/// `null` for a day no finished `ok`/`partial` non-ad-hoc run collected.
	pub live_30d: Vec<Option<DayReviews>>,
}

/// One collected day of a place's reviews, as [`GmbReviews::live_30d`] tells it.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct DayReviews {
	/// Reviews listed at the day's end.
	pub live: u32,
	/// Reviews the day's runs found gone.
	pub lost: u32,
}

/// `GET /me/stick`.
#[skip_serializing_none]
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct StickQuery {
	/// The conductor's ids of the GMBs counted, separated by commas, or `*`; absent, every one of the member's. Empty, none.
	pub gmbs: Option<String>,
}

/// Whether reviews stick: how many of those posted since their place's first scan stay listed.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct StickReport {
	/// Every place's, a place tracked twice once.
	pub overall: Stick,
	/// By stars, most first; a group without reviews is left out.
	pub by_stars: Vec<StickGroup>,
	/// By how many of the place's counted reviews were posted on the same UTC day.
	pub by_burst: Vec<StickGroup>,
	/// By the UTC week they were first seen, its Monday `YYYY-MM-DD`, oldest first.
	pub by_week: Vec<StickGroup>,
	/// Per GMB.
	pub gmbs: Vec<StickGmb>,
}

/// The stick rate of some reviews.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct Stick {
	/// Reviews counted: posted since their place's first scan, as far as their date tells.
	pub posted: u32,
	/// Of which gone now; one that came back is not.
	pub lost: u32,
	/// The rate at each age, shortest first.
	pub points: Vec<StickPoint>,
}

/// The stick rate at an age: Kaplan–Meier, so a review too young counts for the days it has had.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct StickPoint {
	/// Days since a scan first listed the review.
	pub days: u32,
	/// The share still listed after them, 0 to 1; `null` where none was watched that long.
	pub rate: Option<f64>,
	/// How many were watched that long at least.
	pub watched: u32,
}

/// One of a report's groups.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct StickGroup {
	/// What it groups.
	pub name: String,
	/// Its rate.
	#[serde(flatten)]
	pub stick: Stick,
}

/// One GMB's.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct StickGmb {
	/// The conductor's id.
	pub gmb: i64,
	/// Its name.
	pub name: String,
	/// Its rate.
	#[serde(flatten)]
	pub stick: Stick,
}

/// A page of one of the conductor's feeds (`sa_wire::feeds`): charges, usage, notifications.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(schemars::JsonSchema))]
pub struct FeedQuery {
	/// Rows past this id.
	pub after: i64,
	/// At most this many, 1 to [`MAX_PAGE`].
	pub limit: u32,
}
