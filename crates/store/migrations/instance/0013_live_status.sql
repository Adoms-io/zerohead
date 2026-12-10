-- Whether this device shows the live notification (plan/27). Alerts ignore it.
-- Off until the device says otherwise: a phone turns it on, a desktop leaves it off.
ALTER TABLE push_subscriptions ADD COLUMN live INTEGER NOT NULL DEFAULT 0;
