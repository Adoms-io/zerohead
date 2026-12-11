-- Cached model catalogs for each harness and OpenRouter (plan/30, API level 32).

CREATE TABLE model_catalogs (
    catalog_key  TEXT PRIMARY KEY,
    source       TEXT NOT NULL,
    account_note TEXT,
    cli_version  TEXT,
    models_json  TEXT NOT NULL,
    fetched_at   INTEGER NOT NULL,
    problem      TEXT
);
