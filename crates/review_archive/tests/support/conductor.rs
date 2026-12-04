//! What the conductor gives an archive: a snapshot with nothing in it, and a call no Places key is handed.

use std::sync::LazyLock;

use review_archive::{
	core::dto::Snapshot,
	places::{Asked, Tally},
};

pub fn snapshot() -> Snapshot {
	Snapshot {
		gmbs: vec![],
		allowances: Default::default(),
		charges_through: 0,
	}
}

/// No key handed: a place is taken by its id, unasked.
pub fn unhanded() -> Asked<'static> {
	static TALLY: LazyLock<Tally> = LazyLock::new(Tally::default);
	Asked { key: None, tally: &TALLY }
}
