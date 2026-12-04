"""Notes, kept in memory. Titles are required, at most 100 characters, and
unique (case-insensitive): a duplicate title is a 409."""

from datetime import datetime, timezone

from fastapi import APIRouter, Body, Header, Response
from fastapi.responses import JSONResponse

from app.routers.auth import is_authorized, unauthorized

MAX_TITLE = 100
NOTES: dict[str, dict] = {}
NEXT_ID = [1]

router = APIRouter()


@router.get("")
def list_notes():
    items = list(NOTES.values())
    return {"items": items, "total": len(items)}


@router.post("", status_code=201)
def create_note(
    response: Response,
    payload: dict | None = Body(default=None),
    authorization: str | None = Header(default=None),
):
    if not is_authorized(authorization):
        return unauthorized()
    fields = payload or {}
    errors = validate(fields, partial=False)
    if errors:
        return validation_error(errors)
    if title_taken(fields["title"], except_id=None):
        return duplicate_title()
    note_id = f"note_{NEXT_ID[0]}"
    NEXT_ID[0] += 1
    note = {
        "id": note_id,
        "title": fields["title"].strip(),
        "body": fields.get("body", ""),
        "created_at": datetime.now(timezone.utc).isoformat(),
    }
    NOTES[note_id] = note
    response.headers["Location"] = f"/api/notes/{note_id}"
    return note


@router.get("/{note_id}")
def get_note(note_id: str):
    note = NOTES.get(note_id)
    if note is None:
        return not_found()
    return note


@router.patch("/{note_id}")
def update_note(
    note_id: str,
    payload: dict | None = Body(default=None),
    authorization: str | None = Header(default=None),
):
    if not is_authorized(authorization):
        return unauthorized()
    note = NOTES.get(note_id)
    if note is None:
        return not_found()
    fields = payload or {}
    errors = validate(fields, partial=True)
    if errors:
        return validation_error(errors)
    if "title" in fields and title_taken(fields["title"], except_id=note_id):
        return duplicate_title()
    if "title" in fields:
        note["title"] = fields["title"].strip()
    if "body" in fields:
        note["body"] = fields["body"]
    return note


@router.delete("/{note_id}", status_code=204)
def delete_note(note_id: str, authorization: str | None = Header(default=None)):
    if not is_authorized(authorization):
        return unauthorized()
    if NOTES.pop(note_id, None) is None:
        return not_found()
    return Response(status_code=204)


def validate(fields: dict, partial: bool) -> dict:
    """Field errors for a note body. With `partial`, fields may be missing."""
    errors = {}
    title = fields.get("title")
    if "title" not in fields:
        if not partial:
            errors["title"] = "is required"
    elif not isinstance(title, str) or not title.strip():
        errors["title"] = "must be a non-empty string"
    elif len(title) > MAX_TITLE:
        errors["title"] = f"must be at most {MAX_TITLE} characters"
    if "body" in fields and not isinstance(fields["body"], str):
        errors["body"] = "must be a string"
    return errors


def title_taken(title: str, except_id: str | None) -> bool:
    """True when another note already has this title (ignoring case)."""
    wanted = title.strip().lower()
    return any(
        note["id"] != except_id and note["title"].lower() == wanted
        for note in NOTES.values()
    )


def validation_error(errors: dict) -> JSONResponse:
    return JSONResponse(status_code=400, content={"error": "validation", "fields": errors})


def duplicate_title() -> JSONResponse:
    return JSONResponse(status_code=409, content={"error": "duplicate_title"})


def not_found() -> JSONResponse:
    return JSONResponse(status_code=404, content={"error": "not_found"})
