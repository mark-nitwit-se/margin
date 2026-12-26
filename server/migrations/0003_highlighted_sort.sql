-- The built-in view "Recently highlighted" was in the order of the last change of any kind, which reading progress
-- also makes. It now has the order of the newest highlight. A view that its user changed stays as it is.

UPDATE views SET sort = 'highlighted' WHERE name = 'Recently highlighted' AND query = 'highlights__gt:0' AND sort = 'updated';
