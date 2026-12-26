-- What an API token opens (see `Scope` in auth.rs): `add` saves links and nothing else, `read` also reads the library. It
-- is chosen when the token is made. The tokens from before this could only add links, and stay that way.
ALTER TABLE api_tokens ADD COLUMN scope TEXT NOT NULL DEFAULT 'add' CHECK (scope IN ('add', 'read'));
