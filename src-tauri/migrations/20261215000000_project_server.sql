ALTER TABLE projects ADD COLUMN server TEXT NOT NULL DEFAULT 'php'
    CHECK (server IN ('php', 'laravel-rust', 'laravel-go', 'custom'));
