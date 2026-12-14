-- Recheck an existing draft without ever re-reading its answer key.
ALTER TABLE jobs ADD COLUMN figures_only INTEGER NOT NULL DEFAULT 0 CHECK (figures_only IN (0,1));
