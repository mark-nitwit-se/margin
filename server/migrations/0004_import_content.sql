-- The content ZIP of an import (Readwise Reader), as a path in the data folder. The `import_content` jobs of the
-- import read it. Empty when there is no such file, or when the jobs are done and the file is deleted.

ALTER TABLE imports ADD COLUMN content_path TEXT;
