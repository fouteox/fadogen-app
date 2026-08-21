-- Email used for Let's Encrypt (ACME) registration when Traefik obtains
-- certificates via the DNS-01 challenge on provisioned servers.
ALTER TABLE settings ADD COLUMN acme_email TEXT;
