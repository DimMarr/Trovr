-- Whether the identity provider vouched for the user's email (`email_verified`
-- claim). Sharing by email only trusts verified provider addresses, so nobody
-- can receive shares meant for someone else by claiming their address.
-- Internal accounts have no verification yet and stay FALSE.
ALTER TABLE users ADD COLUMN email_verified BOOLEAN NOT NULL DEFAULT FALSE;

-- Sharing looks users up by case-insensitive email.
CREATE INDEX idx_users_lower_email ON users (lower(email));
