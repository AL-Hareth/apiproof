"""The notes API: every route lives under /api.

Run with: python3 -m uvicorn app.main:app --port 8000
"""

from fastapi import FastAPI, Request
from fastapi.exceptions import RequestValidationError
from fastapi.responses import JSONResponse

from app.routers import auth, notes

app = FastAPI(title="Notes API")


@app.get("/api/health")
def health():
    return {"status": "ok"}


app.include_router(auth.router, prefix="/api")
app.include_router(notes.router, prefix="/api/notes")


@app.exception_handler(RequestValidationError)
async def invalid_request(request: Request, error: RequestValidationError):
    """Malformed request bodies are a 400, like the other validation errors."""
    return JSONResponse(
        status_code=400,
        content={"error": "validation", "fields": {"body": "must be a JSON object"}},
    )
