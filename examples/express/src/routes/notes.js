// Notes, kept in memory. Titles are required, at most 100 characters, and
// unique (case-insensitive): a duplicate title is a 409.
const express = require('express');
const { requireAuth } = require('./auth');

const MAX_TITLE = 100;

function createRouter() {
  const notes = new Map();
  let nextId = 1;
  const router = express.Router();

  router.get('/', (req, res) => {
    const items = [...notes.values()];
    res.json({ items, total: items.length });
  });

  router.post('/', requireAuth, (req, res) => {
    const errors = validate(req.body, false);
    if (errors) {
      return res.status(400).json({ error: 'validation', fields: errors });
    }
    if (titleTaken(notes, req.body.title, null)) {
      return res.status(409).json({ error: 'duplicate_title' });
    }
    const note = {
      id: `note_${nextId++}`,
      title: req.body.title.trim(),
      body: req.body.body || '',
      created_at: new Date().toISOString(),
    };
    notes.set(note.id, note);
    return res.status(201).location(`/api/notes/${note.id}`).json(note);
  });

  router.get('/:id', (req, res) => {
    const note = notes.get(req.params.id);
    if (!note) {
      return res.status(404).json({ error: 'not_found' });
    }
    return res.json(note);
  });

  router.patch('/:id', requireAuth, (req, res) => {
    const note = notes.get(req.params.id);
    if (!note) {
      return res.status(404).json({ error: 'not_found' });
    }
    const errors = validate(req.body, true);
    if (errors) {
      return res.status(400).json({ error: 'validation', fields: errors });
    }
    if (req.body.title !== undefined && titleTaken(notes, req.body.title, note.id)) {
      return res.status(409).json({ error: 'duplicate_title' });
    }
    if (req.body.title !== undefined) {
      note.title = req.body.title.trim();
    }
    if (req.body.body !== undefined) {
      note.body = req.body.body;
    }
    return res.json(note);
  });

  router.delete('/:id', requireAuth, (req, res) => {
    if (!notes.delete(req.params.id)) {
      return res.status(404).json({ error: 'not_found' });
    }
    return res.status(204).end();
  });

  return router;
}

// Field errors for a note body, or null. With `partial`, fields may be missing.
function validate(body, partial) {
  const errors = {};
  const fields = body || {};
  if (fields.title === undefined) {
    if (!partial) {
      errors.title = 'is required';
    }
  } else if (typeof fields.title !== 'string' || fields.title.trim() === '') {
    errors.title = 'must be a non-empty string';
  } else if (fields.title.length > MAX_TITLE) {
    errors.title = `must be at most ${MAX_TITLE} characters`;
  }
  if (fields.body !== undefined && typeof fields.body !== 'string') {
    errors.body = 'must be a string';
  }
  return Object.keys(errors).length > 0 ? errors : null;
}

// True when another note already has this title (ignoring case).
function titleTaken(notes, title, exceptId) {
  const wanted = title.trim().toLowerCase();
  return [...notes.values()].some(
    (note) => note.id !== exceptId && note.title.toLowerCase() === wanted,
  );
}

module.exports = { createRouter };
