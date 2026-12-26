-- Home had two fixed cards, "Quick reads" and "Long reads". The built-in views with these names take their place.
-- A view with another query is the user's own, and stays as it is.
UPDATE views SET on_home = TRUE
WHERE (name = 'Quick reads' AND query = 'feed:false AND words__gt:0 AND words__lt:1200')
   OR (name = 'Long reads' AND query = 'feed:false AND words__gt:4000');
