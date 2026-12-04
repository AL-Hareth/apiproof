"""Login and the current user. One demo account; its credentials come from
APP_USERNAME and APP_PASSWORD (default demo / demo-password, test only)."""

import os
import secrets

from fastapi import APIRouter, Body, Header
from fastapi.responses import JSONResponse

USERNAME = os.environ.get("APP_USERNAME", "demo")
PASSWORD = os.environ.get("APP_PASSWORD", "demo-password")
TOKENS: set[str] = set()

router = APIRouter()


@router.post("/auth/login")
def login(payload: dict | None = Body(default=None)):
    fields = payload or {}
    if fields.get("username") != USERNAME or fields.get("password") != PASSWORD:
        return JSONResponse(status_code=401, content={"error": "invalid_credentials"})
    token = secrets.token_hex(16)
    TOKENS.add(token)
    return {"token": token}


@router.get("/me")
def me(authorization: str | None = Header(default=None)):
    if not is_authorized(authorization):
        return unauthorized()
    return {"username": USERNAME}


def is_authorized(authorization: str | None) -> bool:
    """True for an `Authorization: Bearer <token>` header with a known token."""
    if authorization is None or not authorization.startswith("Bearer "):
        return False
    return authorization[len("Bearer "):] in TOKENS


def unauthorized() -> JSONResponse:
    return JSONResponse(status_code=401, content={"error": "unauthorized"})
