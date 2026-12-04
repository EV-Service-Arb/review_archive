//! The Places answers this archive bought, the latest per request: its own cache (`crate::places`).

use eyre::WrapErr;
use jiff::Timestamp;
use review_archive_core::fmt_ts;

use super::{Store, parse_ts};
use crate::places::key_of;

impl Store {
	/// The answer kept for `request`, and when it was fetched.
	pub(crate) async fn place_answer(&self, request: &str) -> eyre::Result<Option<(serde_json::Value, Timestamp)>> {
		let row: Option<(String, String)> = sqlx::query_as("SELECT answer, fetched_at FROM places_answers WHERE key = ?")
			.bind(&key_of(request)[..])
			.fetch_optional(&self.pool)
			.await
			.wrap_err("reading a kept Places answer")?;
		row.map(|(answer, at)| Ok((serde_json::from_str(&answer).wrap_err("a kept Places answer")?, parse_ts(&at)?)))
			.transpose()
	}

	/// `answer` kept as `request`'s latest.
	pub(crate) async fn keep_place_answer(&self, request: &str, answer: &serde_json::Value, now: Timestamp) -> eyre::Result<()> {
		sqlx::query(
			"INSERT INTO places_answers (key, request, answer, fetched_at) VALUES (?, ?, ?, ?)
			 ON CONFLICT (key) DO UPDATE SET answer = excluded.answer, fetched_at = excluded.fetched_at",
		)
		.bind(&key_of(request)[..])
		.bind(request)
		.bind(answer.to_string())
		.bind(fmt_ts(now))
		.execute(&self.pool)
		.await
		.wrap_err("keeping a Places answer")?;
		Ok(())
	}
}
