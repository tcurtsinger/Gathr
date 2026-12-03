-- How an account signs in, when not by its engine's own sign-in (NULL): `bedrock`, a Codex account on an
-- Amazon Bedrock API key that Codex keeps in the account's folder.
ALTER TABLE accounts ADD COLUMN kind TEXT;
