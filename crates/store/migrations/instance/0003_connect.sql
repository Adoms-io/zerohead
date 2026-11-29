-- zerohead Connect: devices that reach this computer through the relay.

-- A Connect device in the install's device list. Its token_hash is 'connect:<id>', which no
-- SHA-256 hex digest of a device token can equal, so it can never sign in on /ws.
ALTER TABLE devices ADD COLUMN connect_device_id TEXT;
CREATE UNIQUE INDEX devices_connect_device_id ON devices (connect_device_id);

-- What this computer remembers about each Connect device whether or not it is in the device
-- list: the public key pinned the first time it connected (PROTOCOL.md section 7.3 step 4) and
-- the owner's refusal. Kept when the device is revoked and when the install is unlinked.
CREATE TABLE connect_devices (
    connect_device_id TEXT PRIMARY KEY,
    name              TEXT NOT NULL,
    public_key        BLOB,
    refused_at        INTEGER,
    first_seen_at     INTEGER NOT NULL,
    last_seen_at      INTEGER,
    updated_at        INTEGER NOT NULL
);
