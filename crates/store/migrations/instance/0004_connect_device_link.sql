-- The computer (link) each Connect device last connected under, so the status lists the devices
-- of the current link, and refused ones whatever link they came from.
ALTER TABLE connect_devices ADD COLUMN computer_id TEXT;
