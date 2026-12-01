-- The last program the owner connected for a harness, kept after Disconnect so a tool installed
-- somewhere zerohead does not look still shows as installed.

CREATE TABLE harness_paths (
    harness TEXT PRIMARY KEY,
    path    TEXT NOT NULL
);
