//! Who pays for a walk and what it may take. What a payer may take is the conductor's, in steps:
//! their mirrored allowance less the steps of the charges the feed holds past the conductor's cursor.

use eyre::WrapErr;
use jiff::{SignedDuration, Timestamp};
use review_archive_core::{
	TargetId, fmt_ts,
	walks::{FIRST_SCREEN, Walks},
};

use super::{Store, parse_ts};

/// Who pays for a scan of a target, and how many steps its walk may take.
#[derive(Clone, Debug)]
pub struct Bill {
	/// As [`Store::bill`] picks them, by `sub`.
	pub payers: Vec<String>,
	/// What they may take together, within what the account has left this hour.
	pub allowance: i64,
}

/// What the account may still take this hour.
#[derive(Clone, Copy, Debug)]
pub struct Rail {
	/// Steps left in the window.
	pub left: i64,
	/// When a walk can start again, if one cannot now.
	pub reopens_at: Option<Timestamp>,
}

impl Store {
	/// What `payers` may take together: each one's mirrored allowance less an equal share of the
	/// steps of every charge past `charges_through` naming them, none below 0; `None` when one of
	/// them may take any. A `sub` the conductor told of nothing holds 0.
	pub async fn holdings(&self, payers: &[String]) -> eyre::Result<Option<i64>> {
		let (unbounded, steps): (bool, i64) = sqlx::query_as(
			"WITH charged AS (
			     SELECT c.payers, (SELECT COALESCE(SUM(w.units), 0) FROM walk_usage w WHERE w.run_id = c.run_id) AS steps
			     FROM token_charges c WHERE c.id > (SELECT charges_through FROM mirror_cursor)
			 ), owed AS (
			     SELECT j.value AS sub, SUM((c.steps + json_array_length(c.payers) - 1) / json_array_length(c.payers)) AS owed
			     FROM charged c, json_each(c.payers) j
			     GROUP BY j.value
			 )
			 SELECT COALESCE(MAX(b.sub IS NOT NULL AND b.steps IS NULL), 0), COALESCE(SUM(MAX(COALESCE(b.steps, 0) - COALESCE(o.owed, 0), 0)), 0)
			 FROM json_each(?) p LEFT JOIN mirror_allowances b ON b.sub = p.value LEFT JOIN owed o ON o.sub = p.value",
		)
		.bind(serde_json::to_string(payers)?)
		.fetch_one(&self.pool)
		.await
		.wrap_err("reckoning what payers hold")?;
		Ok((!unbounded).then_some(steps))
	}

	/// Who pays for scanning `target` now, and what the walk may take: for `job`, the member who
	/// asked for it, or no one for the operator's; for an `ad_hoc` look, no one; else its trackers.
	pub async fn bill(&self, target: TargetId, job: Option<i64>, ad_hoc: bool, now: Timestamp, cfg: &Walks) -> eyre::Result<Bill> {
		let rail = self.rail(now, cfg).await?;
		let payers = match job {
			Some(id) => {
				let (by, sub): (Option<i64>, Option<String>) = sqlx::query_as("SELECT j.requested_by, p.sub FROM jobs j LEFT JOIN people p ON p.id = j.requested_by WHERE j.id = ?")
					.bind(id)
					.fetch_one(&self.pool)
					.await
					.wrap_err_with(|| format!("loading who asked for job {id}"))?;
				by.map(|by| sub.unwrap_or_else(|| panic!("person {by} asked for job {id} signed in, so has a sub")))
					.into_iter()
					.collect()
			}
			None if ad_hoc => Vec::new(),
			None => self.trackers(target).await?,
		};
		if payers.is_empty() {
			return Ok(Bill { payers, allowance: rail.left });
		}
		let held = self.holdings(&payers).await?;
		Ok(Bill {
			payers,
			allowance: held.map_or(rail.left, |h| h.min(rail.left)),
		})
	}

	/// Whether the members tracking `target` may take too few steps together for a walk to read anything.
	pub async fn held(&self, target: TargetId) -> eyre::Result<bool> {
		let payers = self.trackers(target).await?;
		if payers.is_empty() {
			return Ok(false);
		}
		Ok(self.holdings(&payers).await?.is_some_and(|h| h < FIRST_SCREEN))
	}

	/// What the walks of the last hour left of `steps_per_hour`.
	pub async fn rail(&self, now: Timestamp, cfg: &Walks) -> eyre::Result<Rail> {
		let window: Vec<(String, i64)> = sqlx::query_as("SELECT finished_at, walked FROM runs WHERE finished_at > ? AND walked > 0 ORDER BY finished_at")
			.bind(fmt_ts(now - SignedDuration::from_hours(1)))
			.fetch_all(&self.pool)
			.await
			.wrap_err("summing the last hour's steps")?;
		let mut spent: i64 = window.iter().map(|(_, t)| t).sum();
		let left = (cfg.steps_per_hour - spent).max(0);
		let mut reopens_at = None;
		if left < FIRST_SCREEN {
			for (at, t) in &window {
				spent -= t;
				if cfg.steps_per_hour - spent >= FIRST_SCREEN {
					reopens_at = Some(parse_ts(at)? + SignedDuration::from_hours(1));
					break;
				}
			}
			assert!(
				reopens_at.is_some(),
				"steps_per_hour ({}) is below a walk's first screen, which `Walks::check` refuses",
				cfg.steps_per_hour
			);
		}
		Ok(Rail { left, reopens_at })
	}

	/// The owners of the verified GMBs switched on with a track of `target` on, by `sub`.
	async fn trackers(&self, target: TargetId) -> eyre::Result<Vec<String>> {
		sqlx::query_scalar(
			"SELECT DISTINCT m.owner FROM tracks k JOIN gmb_mirror m ON m.id = k.gmb_id WHERE k.target_id = ? AND k.enabled AND m.enabled AND m.state = 'verified' ORDER BY m.owner",
		)
		.bind(target.0)
		.fetch_all(&self.pool)
		.await
		.wrap_err("listing who tracks a target")
	}
}
