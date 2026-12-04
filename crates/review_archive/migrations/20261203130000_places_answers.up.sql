-- the Places answers this archive bought on the keys the conductor handed, the latest per request
CREATE TABLE places_answers (
	-- SHA-256 of the request: method, URL, field mask and body, a line each
	key BLOB PRIMARY KEY CHECK (length(key) = 32),
	request TEXT NOT NULL,
	answer TEXT NOT NULL,
	fetched_at TEXT NOT NULL
) STRICT;
