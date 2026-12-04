//! What a walk spends of the signed-in account's exposure, in steps: the account's own hour, and
//! the walk's meter. What a step is charged is the conductor's; here a step is a step.

use std::{
	collections::BTreeMap,
	sync::{Arc, Mutex},
};

pub use sa_wire::prices::WalkStep;
use serde::{Deserialize, Serialize};
use smart_default::SmartDefault;

/// A walk is not started on less: with it, it reads at least the list's first screen (open, Reviews, sort).
pub const FIRST_SCREEN: i64 = 3;

/// The account's own limit.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, SmartDefault)]
#[cfg_attr(feature = "settings", derive(schemars::JsonSchema, v_utils::macros::SettingsNested))]
#[serde(default, deny_unknown_fields)]
pub struct Walks {
	/// Steps all walks together take in any hour at most, whoever pays: Maps closes until older walks leave the window.
	#[default(120)]
	pub steps_per_hour: i64,
}

impl Walks {
	/// Refused below a walk's first screen: no walk would ever start.
	pub fn check(&self) -> Result<(), String> {
		match self.steps_per_hour >= FIRST_SCREEN {
			true => Ok(()),
			false => Err(format!("walks.steps_per_hour ({}) is below a walk's first screen ({FIRST_SCREEN})", self.steps_per_hour)),
		}
	}
}

/// What a walk may take, and has.
#[derive(Debug)]
pub struct Meter {
	/// Steps; `None` for a walk nothing of is stored, which counts nothing.
	allowance: Option<i64>,
	steps: Steps,
}
impl Meter {
	/// A walk that may take `allowance` steps.
	pub fn new(allowance: i64) -> Self {
		Self {
			allowance: Some(allowance),
			steps: Steps::default(),
		}
	}

	/// For a walk nothing of is stored: no one to charge and no hour to keep.
	pub fn uncounted() -> Self {
		Self {
			allowance: None,
			steps: Steps::default(),
		}
	}

	/// Takes `step`, whatever is left: the steps a walk cannot do without.
	pub fn spend(&mut self, step: WalkStep) {
		self.steps.add(step);
	}

	/// Takes `step` if it fits; `false`: the walk is at its allowance.
	pub fn try_spend(&mut self, step: WalkStep) -> bool {
		let fits = self.allowance.is_none_or(|a| self.spent() < a);
		if fits {
			self.steps.add(step);
		}
		fits
	}

	/// Whether what is left reads at least the list's first screen.
	pub fn affords_first_screen(&self) -> bool {
		self.allowance.is_none_or(|a| a - self.spent() >= FIRST_SCREEN)
	}

	/// Steps taken so far.
	pub fn spent(&self) -> i64 {
		self.steps.now().values().sum()
	}

	/// How many times each step was done, readable while the walk holds the meter.
	pub fn steps(&self) -> Steps {
		self.steps.clone()
	}
}

/// A walk's steps done; every clone reads the same walk.
#[derive(Clone, Debug, Default)]
pub struct Steps(Arc<Mutex<BTreeMap<WalkStep, i64>>>);
impl Steps {
	/// So far.
	pub fn now(&self) -> BTreeMap<WalkStep, i64> {
		self.0.lock().expect("held only to count or copy").clone()
	}

	fn add(&self, step: WalkStep) {
		*self.0.lock().expect("held only to count or copy").entry(step).or_default() += 1;
	}
}
