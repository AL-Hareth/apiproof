# Notes API (Express)

A small in-memory notes API, used to evaluate apiproof's agent skill (see `../README.md`). It has the same API as `../fastapi/`.

```bash
npm install
npm start          # http://127.0.0.1:3000, or set PORT
```

Every route is under `/api`. Log in with the test-only account `demo` / `demo-password` (override it with `APP_USERNAME` and `APP_PASSWORD`), then send `Authorization: Bearer <token>`.

The routes are in `src/app.js` and `src/routes/`. `eval/expected-inventory.json` is the answer key for the evals. Don't give it to the agent being evaluated.
