-- Each signing secret is sealed with the settings key, bound to its webhook's id, and every
-- read answers it redacted to the last four characters of its plaintext, kept here. The fill
-- seals each secret an earlier release stored plain and sets its last four characters.
ALTER TABLE webhooks ADD COLUMN secret_tail TEXT;
