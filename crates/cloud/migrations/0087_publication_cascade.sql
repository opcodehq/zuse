-- Deleting a publication removes its versions and audit rows. 0085 is
-- already applied, so the cascade is added here instead of editing it.
ALTER TABLE zuse_rust_publication_versions
  DROP CONSTRAINT IF EXISTS zuse_rust_publication_versions_publication_id_fkey,
  ADD CONSTRAINT zuse_rust_publication_versions_publication_id_fkey
    FOREIGN KEY (publication_id) REFERENCES zuse_rust_publications(publication_id) ON DELETE CASCADE;
ALTER TABLE zuse_rust_publication_audit
  DROP CONSTRAINT IF EXISTS zuse_rust_publication_audit_publication_id_fkey,
  ADD CONSTRAINT zuse_rust_publication_audit_publication_id_fkey
    FOREIGN KEY (publication_id) REFERENCES zuse_rust_publications(publication_id) ON DELETE CASCADE;
