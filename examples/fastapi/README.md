# Notes API (FastAPI)

A small in-memory notes API, used to evaluate apiproof's agent skill (see `../README.md`). It has the same API as `../express/`.

```bash
pip install -r requirements.txt
python3 -m uvicorn app.main:app --port 8000      # http://127.0.0.1:8000
```

Every route is under `/api`. Log in with the test-only account `demo` / `demo-password` (override it with `APP_USERNAME` and `APP_PASSWORD`), then send `Authorization: Bearer <token>`.

The routes are in `app/main.py` and `app/routers/`. `eval/expected-inventory.json` is the answer key for the evals. Don't give it to the agent being evaluated.
