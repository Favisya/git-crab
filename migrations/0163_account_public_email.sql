-- A verified primary email remains private until its owner chooses to publish it.
ALTER TABLE accounts ADD COLUMN public_email text;
