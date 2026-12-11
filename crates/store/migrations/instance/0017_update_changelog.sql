-- Signed release notes for the available update and the installed version, plus the last
-- version whose "What's new" banner was dismissed (`plan/37`).
ALTER TABLE update_state ADD COLUMN available_notes TEXT;
ALTER TABLE update_state ADD COLUMN installed_notes TEXT;
ALTER TABLE update_state ADD COLUMN seen_notes_version TEXT;
