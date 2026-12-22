-- the conductor's feed of its GBPs' place pages: a row each walk reads the overview, per GMB tracking its place;
-- no FK: purging a place leaves it.
CREATE TABLE profile_feed (
	seq INTEGER PRIMARY KEY AUTOINCREMENT,
	gmb_id INTEGER NOT NULL,
	seen_at TEXT NOT NULL,
	-- the page's, of its target
	lang TEXT NOT NULL,
	-- sa_wire::feeds::Header as JSON; NULL: Maps showed no place for the id
	header TEXT
) STRICT;
