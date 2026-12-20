"""Orders service: HTTP API, persistence and events."""
from fastapi import FastAPI

from .routes import router

app = FastAPI()
app.include_router(router)
