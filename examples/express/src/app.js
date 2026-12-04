// The notes API: every route lives under /api.
const express = require('express');
const auth = require('./routes/auth');
const notes = require('./routes/notes');

function createApp() {
  const app = express();
  app.use(express.json());

  const api = express.Router();
  api.get('/health', (req, res) => {
    res.json({ status: 'ok' });
  });
  api.use(auth.router);
  api.use('/notes', notes.createRouter());

  app.use('/api', api);
  app.use((req, res) => {
    res.status(404).json({ error: 'not_found' });
  });
  app.use((err, req, res, next) => {
    if (err.type === 'entity.parse.failed') {
      return res.status(400).json({ error: 'validation', fields: { body: 'must be valid JSON' } });
    }
    return next(err);
  });
  return app;
}

module.exports = { createApp };
