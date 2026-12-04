-- what a walk may take and is charged is the conductor's: here, steps only

-- what each person's walks may take as of the conductor's last snapshot, in steps; NULL, every step is free
CREATE TABLE mirror_allowances (
	sub TEXT PRIMARY KEY,
	steps INTEGER CHECK (steps IS NULL OR steps >= 0)
);
DROP TABLE mirror_balances;
DROP TABLE mirror_prices;

-- a charge says what its run did (walk_usage), never what it costs
CREATE TABLE token_charges_new (
	id INTEGER PRIMARY KEY AUTOINCREMENT,
	run_id INTEGER NOT NULL,
	-- JSON array of subs
	payers TEXT NOT NULL CHECK (json_array_length(payers) > 0),
	kick_back INTEGER NOT NULL CHECK (kick_back IN (0, 1)),
	label TEXT NOT NULL,
	at TEXT NOT NULL
);
INSERT INTO token_charges_new (id, run_id, payers, kick_back, label, at) SELECT id, run_id, payers, kick_back, label, at FROM token_charges;
DROP TABLE token_charges;
ALTER TABLE token_charges_new RENAME TO token_charges;

-- the steps a run's walk took
ALTER TABLE runs RENAME COLUMN tokens TO walked;
UPDATE runs SET walked = (SELECT COALESCE(SUM(units), 0) FROM walk_usage w WHERE w.run_id = runs.id);
