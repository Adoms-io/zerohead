-- A plan with no practical limit on computers or account devices, for the owner's own use.
-- Which account is on it is data in the live database (account_plans), set by hand and never
-- written in this repository. Devices paired to a computer by code keep their own per-computer
-- limit (PAIRED_DEVICES_PER_COMPUTER), which is a guard, not a plan.
INSERT OR IGNORE INTO "plans" ("id", "max_computers", "max_devices", "created_at")
VALUES ('unlimited', 1000000, 1000000, 0);
