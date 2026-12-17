"""Unit tests for Milestone B2 embedding adapter & Milestone C1 Blender host contract."""
from __future__ import annotations

import json
from pathlib import Path
import tempfile
import unittest

import numpy as np

from workers.embed.adapter import (
    EmbeddingAdapter,
    GEMMA2_256,
    GEMMA2_768,
    SpaceMismatchError,
    cosine_score,
    format_document_prompt,
    format_query_prompt,
    truncate_and_normalize,
    validate_and_normalize,
)
from hosts.blender.motif_blender import BlenderReceiptTracker, SceneSnapshot


class TestEmbeddingAdapter(unittest.TestCase):
    def test_prompt_pairs_and_normalization(self) -> None:
        adapter = EmbeddingAdapter(GEMMA2_768)
        qp, qv = adapter.encode_text("soft piano", is_query=True)
        dp, dv = adapter.encode_text("soft piano loop", is_query=False, title="North")
        self.assertEqual(qp, "task: search result | query: soft piano")
        self.assertEqual(dp, "title: North | text: soft piano loop")
        self.assertEqual(qv.shape, (768,))
        self.assertAlmostEqual(float(np.linalg.norm(qv)), 1.0, places=5)
        self.assertTrue(np.all(np.isfinite(qv)))
        self.assertGreater(cosine_score(qv, GEMMA2_768, dv, GEMMA2_768), 0.2)
        self.assertEqual(
            format_query_prompt("fn reconcile", mode="code"),
            "task: code retrieval | query: fn reconcile",
        )
        self.assertEqual(format_document_prompt(None, "hello"), "title: none | text: hello")

    def test_dimension_and_space_mismatch_rejected(self) -> None:
        adapter = EmbeddingAdapter(GEMMA2_768)
        _, v768 = adapter.encode_text("kick drum", is_query=True)
        v256 = truncate_and_normalize(v768, 256)
        self.assertEqual(v256.shape, (256,))
        with self.assertRaises(SpaceMismatchError):
            validate_and_normalize(v256, 768)
        with self.assertRaises(SpaceMismatchError):
            cosine_score(v768, GEMMA2_768, v256, GEMMA2_256)
        with self.assertRaises(ValueError):
            validate_and_normalize([float("nan")] * 4, 4)

    def test_unavailable_model_falls_back_explicitly(self) -> None:
        adapter = EmbeddingAdapter(GEMMA2_768, available=False)
        with self.assertRaises(RuntimeError):
            adapter.encode_text("kick", is_query=True)
        ping = adapter.handle_jsonl_request(json.dumps({"id": 1, "op": "ping"}))
        self.assertTrue(ping["ok"])
        self.assertFalse(ping["available"])


class TestBlenderHostContract(unittest.TestCase):
    def test_clean_dirty_cancel_and_conflict_receipts(self) -> None:
        tracker = BlenderReceiptTracker("4.5.0-lts")
        hello = tracker.hello()
        self.assertEqual(hello["host"], "blender")
        self.assertTrue(hello["capabilities"]["export_tracking"])

        with tempfile.TemporaryDirectory() as td:
            out_clean = Path(td) / "orbit_001.png"
            out_dirty = Path(td) / "orbit_dirty.png"
            out_cancel = Path(td) / "orbit_cancel.png"
            out_conflict = Path(td) / "orbit_conflict.png"

            # 1. Clean saved scene export -> recorded edge bound to saved revision
            clean_snap = SceneSnapshot("snap-clean", "/proj/Orbit.blend", "rev-scene-4", False, 100)
            j1 = tracker.begin_render(clean_snap, out_clean)
            out_clean.write_bytes(b"PNG-CLEAN-BYTES")
            edge1 = tracker.complete_render(j1.job_id)
            self.assertIsNotNone(edge1)
            assert edge1 is not None
            self.assertEqual(edge1["target_rev"], "rev-scene-4")
            self.assertFalse(edge1["is_dirty_snapshot"])

            # 2. Dirty unsaved scene export -> MUST NOT bind to saved_revision_id!
            dirty_snap = SceneSnapshot("snap-dirty-9", "/proj/Orbit.blend", "rev-scene-4", True, 200)
            j2 = tracker.begin_render(dirty_snap, out_dirty)
            out_dirty.write_bytes(b"PNG-DIRTY-BYTES")
            edge2 = tracker.complete_render(j2.job_id)
            self.assertIsNotNone(edge2)
            assert edge2 is not None
            self.assertIsNone(edge2["target_rev"])
            self.assertEqual(edge2["target_snapshot"], "snap-dirty-9")
            self.assertTrue(edge2["is_dirty_snapshot"])

            # 3. Canceled render leaving readable file + late completion -> zero edge!
            j3 = tracker.begin_render(clean_snap, out_cancel)
            out_cancel.write_bytes(b"PARTIAL-READABLE")
            tracker.cancel_render(j3.job_id)
            self.assertIsNone(tracker.complete_render(j3.job_id))

            # 4. Two concurrent jobs targeting the same path -> stays unresolved!
            ja = tracker.begin_render(clean_snap, out_conflict)
            jb = tracker.begin_render(dirty_snap, out_conflict)
            out_conflict.write_bytes(b"AMBIGUOUS-BYTES")
            self.assertIsNone(tracker.complete_render(ja.job_id))
            self.assertEqual(len(tracker.unresolved_outputs), 1)
            # Cancel jb cleanly so no spurious claim
            tracker.cancel_render(jb.job_id)

            self.assertEqual(len(tracker.recorded_edges), 2)


if __name__ == "__main__":
    unittest.main()
