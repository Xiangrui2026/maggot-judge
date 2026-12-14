-- A full paper submitted by a student and an imported paper both use the
-- original PDF for objective answers. Imported remains the teacher-upload flag.
ALTER TABLE attempts ADD COLUMN paper_answers INTEGER NOT NULL DEFAULT 0
    CHECK (paper_answers IN (0,1) AND (paper_answers=0 OR has_sheet=1));
ALTER TABLE attempts ADD COLUMN scan_record TEXT;
