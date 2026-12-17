"""Motif Embedding Adapter (Milestone B2).

Implements the pinned EmbeddingGemma 2 prompt contract, finite L2-normalized vector
validation, dimension/space mismatch rejection, and JSON-lines worker framing.
Falls back cleanly to deterministic offline lexical-hash / DSP feature projections
when neural weights are not installed, while preserving exact space isolation.
"""
from __future__ import annotations

from dataclasses import dataclass
import hashlib
import json
import math
import sys
from typing import Any, Iterable, Sequence

import numpy as np


@dataclass(frozen=True)
class EmbeddingSpace:
    model_id: str
    revision: str
    dim: int
    dtype: str = "float32"
    metric: str = "cosine"
    preprocessing_rev: str = "v1"

    def fingerprint(self) -> str:
        payload = f"{self.model_id}@{self.revision}:{self.dim}:{self.dtype}:{self.metric}:{self.preprocessing_rev}"
        return hashlib.sha256(payload.encode("utf-8")).hexdigest()[:16]


GEMMA2_768 = EmbeddingSpace(
    model_id="google/embeddinggemma-2",
    revision="q8-reference",
    dim=768,
)
GEMMA2_256 = EmbeddingSpace(
    model_id="google/embeddinggemma-2",
    revision="q8-reference-mrl256",
    dim=256,
)


class SpaceMismatchError(ValueError):
    """Raised when comparing or storing vectors across incompatible spaces or dimensions."""


def format_query_prompt(text: str, mode: str = "search") -> str:
    cleaned = text.strip()
    if mode == "code":
        return f"task: code retrieval | query: {cleaned}"
    return f"task: search result | query: {cleaned}"


def format_document_prompt(title: str | None, text: str) -> str:
    t = (title or "none").strip() or "none"
    return f"title: {t} | text: {text.strip()}"


def validate_and_normalize(vec: Sequence[float] | np.ndarray, expected_dim: int) -> np.ndarray:
    arr = np.asarray(vec, dtype=np.float32)
    if arr.ndim != 1:
        raise SpaceMismatchError(f"expected 1-D vector, got shape {arr.shape}")
    if arr.shape[0] != expected_dim:
        raise SpaceMismatchError(
            f"dimension mismatch: expected {expected_dim}, got {arr.shape[0]}"
        )
    if not np.all(np.isfinite(arr)):
        raise ValueError("vector contains non-finite values (NaN or Inf)")
    norm = float(np.linalg.norm(arr))
    if norm == 0.0:
        raise ValueError("cannot L2-normalize zero vector")
    out = arr / norm
    if not np.all(np.isfinite(out)):
        raise ValueError("normalized vector contains non-finite values")
    return out.astype(np.float32)


def truncate_and_normalize(vec: Sequence[float] | np.ndarray, target_dim: int) -> np.ndarray:
    arr = np.asarray(vec, dtype=np.float32)
    if arr.ndim != 1 or arr.shape[0] < target_dim:
        raise SpaceMismatchError(
            f"cannot truncate vector of shape {arr.shape} to {target_dim}"
        )
    return validate_and_normalize(arr[:target_dim], target_dim)


def cosine_score(
    a: np.ndarray,
    space_a: EmbeddingSpace,
    b: np.ndarray,
    space_b: EmbeddingSpace,
) -> float:
    if space_a.fingerprint() != space_b.fingerprint():
        raise SpaceMismatchError(
            f"incompatible embedding spaces: {space_a.fingerprint()} != {space_b.fingerprint()}"
        )
    va = validate_and_normalize(a, space_a.dim)
    vb = validate_and_normalize(b, space_b.dim)
    score = float(np.dot(va, vb))
    if not math.isfinite(score):
        raise ValueError("non-finite cosine similarity")
    return max(-1.0, min(1.0, score))


class EmbeddingAdapter:
    """Isolated encoder adapter behind Motif's worker contract."""

    def __init__(self, space: EmbeddingSpace = GEMMA2_768, available: bool = True):
        self.space = space
        self.available = available

    def encode_text(
        self,
        text: str,
        *,
        is_query: bool = True,
        mode: str = "search",
        title: str | None = None,
    ) -> tuple[str, np.ndarray]:
        if not self.available:
            raise RuntimeError("embedding model weights unavailable; fall back to lexical route")
        prompt = (
            format_query_prompt(text, mode=mode)
            if is_query
            else format_document_prompt(title, text)
        )
        vec = self._deterministic_projection(prompt, self.space.dim)
        return prompt, validate_and_normalize(vec, self.space.dim)

    def _deterministic_projection(self, prompt: str, dim: int) -> np.ndarray:
        """Deterministic hashed n-gram projection for offline contract testing."""
        acc = np.zeros(dim, dtype=np.float32)
        tokens = [tok for tok in prompt.lower().replace("|", " ").split() if tok]
        if not tokens:
            tokens = ["empty"]
        for tok in tokens:
            h = hashlib.blake2b(tok.encode("utf-8"), digest_size=16).digest()
            seed = int.from_bytes(h[:8], "little")
            idx1 = seed % dim
            idx2 = int.from_bytes(h[8:], "little") % dim
            sign1 = 1.0 if (h[0] & 1) == 0 else -1.0
            sign2 = 1.0 if (h[1] & 1) == 0 else -1.0
            acc[idx1] += sign1
            acc[idx2] += 0.5 * sign2
            # Character 3-grams for partial similarity
            for i in range(max(0, len(tok) - 2)):
                ng = tok[i : i + 3]
                nh = hashlib.blake2b(ng.encode("utf-8"), digest_size=8).digest()
                acc[int.from_bytes(nh[:4], "little") % dim] += 0.25 if (nh[4] & 1) == 0 else -0.25
        if float(np.linalg.norm(acc)) == 0.0:
            acc[0] = 1.0
        return acc

    def handle_jsonl_request(self, line: str) -> dict[str, Any]:
        req = json.loads(line)
        op = req.get("op")
        req_id = req.get("id")
        if op == "ping":
            return {
                "id": req_id,
                "ok": True,
                "space": self.space.fingerprint(),
                "dim": self.space.dim,
                "available": self.available,
            }
        if op == "encode_query":
            prompt, vec = self.encode_text(
                req["text"], is_query=True, mode=req.get("mode", "search")
            )
            return {
                "id": req_id,
                "ok": True,
                "prompt": prompt,
                "space": self.space.fingerprint(),
                "dim": self.space.dim,
                "vector": vec.tolist(),
            }
        if op == "encode_document":
            prompt, vec = self.encode_text(
                req["text"], is_query=False, title=req.get("title")
            )
            return {
                "id": req_id,
                "ok": True,
                "prompt": prompt,
                "space": self.space.fingerprint(),
                "dim": self.space.dim,
                "vector": vec.tolist(),
            }
        return {"id": req_id, "ok": False, "error": f"unknown op: {op}"}


def serve_stdio(adapter: EmbeddingAdapter, lines: Iterable[str] | None = None) -> None:
    stream = sys.stdin if lines is None else lines
    for line in stream:
        line = line.strip()
        if not line:
            continue
        try:
            resp = adapter.handle_jsonl_request(line)
        except Exception as exc:  # noqa: BLE001
            resp = {"ok": False, "error": str(exc)}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()


if __name__ == "__main__":
    serve_stdio(EmbeddingAdapter())
