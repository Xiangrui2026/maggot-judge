-- Preserve DeepSeek's fast pre-0.2 behavior. A null value means legacy settings.
ALTER TABLE profiles ADD COLUMN thinking TEXT
 CHECK (thinking IS NULL OR thinking IN ('"default"', '"off"', '"low"', '"medium"', '"high"'));
