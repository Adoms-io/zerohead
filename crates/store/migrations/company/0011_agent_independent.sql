-- An agent that works on its own (plan/14): no manager, nobody reports to it, and its own memory.

ALTER TABLE agents ADD COLUMN independent INTEGER NOT NULL DEFAULT 0;
