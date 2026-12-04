ALTER TABLE runs RENAME COLUMN walked TO tokens;

CREATE TABLE token_charges_old (
	id INTEGER PRIMARY KEY AUTOINCREMENT,
	run_id INTEGER NOT NULL,
	payers TEXT NOT NULL CHECK (json_array_length(payers) > 0),
	spent INTEGER NOT NULL CHECK (spent > 0),
	kick_back INTEGER NOT NULL CHECK (kick_back IN (0, 1)),
	label TEXT NOT NULL,
	at TEXT NOT NULL
);
INSERT INTO token_charges_old (id, run_id, payers, spent, kick_back, label, at)
SELECT id, run_id, payers, MAX((SELECT COALESCE(SUM(units), 0) FROM walk_usage w WHERE w.run_id = c.run_id), 1), kick_back, label, at FROM token_charges c;
DROP TABLE token_charges;
ALTER TABLE token_charges_old RENAME TO token_charges;

CREATE TABLE mirror_prices (
	item TEXT PRIMARY KEY,
	price INTEGER NOT NULL CHECK (price >= 0)
);
CREATE TABLE mirror_balances (
	sub TEXT PRIMARY KEY,
	balance INTEGER NOT NULL CHECK (balance >= 0)
);
DROP TABLE mirror_allowances;
