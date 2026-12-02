CREATE TABLE users(
  id BIGSERIAL PRIMARY KEY,
  name TEXT NOT NULL,
  email TEXT NOT NULL UNIQUE,
  passhash TEXT NOT NULL,
  role TEXT NOT NULL DEFAULT 'member' CHECK (role IN ('admin', 'member')),
  created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

INSERT INTO users (name, email, passhash, role) VALUES
  ('Alice Tan',   'alice@example.com', '$2b$12$abcdefghijklmnopqrstuuAbCdEfGhIjKlMnOpQrStUvWxYzAbCdE', 'admin'),
  ('Bob Lim',     'bob@example.com',   '$2b$12$bcdefghijklmnopqrstuvBcDeFgHiJkLmNoPqRsTuVwXyZaBcDeFg', 'member'),
  ('Carol Ng',    'carol@example.com', '$2b$12$cdefghijklmnopqrstuvwCdEfGhIjKlMnOpQrStUvWxYzAbCdEfGh', 'member'),
  ('David Lee',   'david@example.com', '$2b$12$defghijklmnopqrstuvwxDeFgHiJkLmNoPqRsTuVwXyZaBcDeFgHi', 'member'),
  ('Eva Wong',    'eva@example.com',   '$2b$12$efghijklmnopqrstuvwxyEfGhIjKlMnOpQrStUvWxYzAbCdEfGhIj', 'admin');
