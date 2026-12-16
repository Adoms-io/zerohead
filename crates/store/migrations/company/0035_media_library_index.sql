CREATE INDEX idx_attachments_company_created
    ON attachments (created_at DESC, id DESC);
