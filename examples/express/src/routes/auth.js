// Login and the current user. One demo account; its credentials come from
// APP_USERNAME and APP_PASSWORD (default demo / demo-password, test only).
const crypto = require('crypto');
const express = require('express');

const USERNAME = process.env.APP_USERNAME || 'demo';
const PASSWORD = process.env.APP_PASSWORD || 'demo-password';
const tokens = new Set();

const router = express.Router();

router.post('/auth/login', (req, res) => {
  const { username, password } = req.body || {};
  if (username !== USERNAME || password !== PASSWORD) {
    return res.status(401).json({ error: 'invalid_credentials' });
  }
  const token = crypto.randomBytes(16).toString('hex');
  tokens.add(token);
  return res.json({ token });
});

router.get('/me', requireAuth, (req, res) => {
  res.json({ username: USERNAME });
});

// Rejects requests without a valid `Authorization: Bearer <token>` header.
function requireAuth(req, res, next) {
  const header = req.get('Authorization') || '';
  const token = header.startsWith('Bearer ') ? header.slice(7) : '';
  if (!tokens.has(token)) {
    return res.status(401).json({ error: 'unauthorized' });
  }
  return next();
}

module.exports = { router, requireAuth };
