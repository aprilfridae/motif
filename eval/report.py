"""Motif Evaluation Report Harness (Milestone B3).

Computes nDCG@10, Hit@k, MRR, and paired route comparison from the companion
evaluation fixtures (`docs/engineering/lab/rankings.json`, `drums/rankings.json`,
`drums/similarity.json`).
"""
from __future__ import annotations

import argparse
import json
import math
from pathlib import Path
from typing import Any


def dcg_at_k(relevances: list[float], k: int) -> float:
    total = 0.0
    for i, rel in enumerate(relevances[:k], start=1):
        if rel > 0:
            total += (2.0**rel - 1.0) / math.log2(i + 1)
    return total


def ndcg_at_k(relevances: list[float], ideal: list[float], k: int = 10) -> float:
    denom = dcg_at_k(sorted(ideal, reverse=True), k)
    if denom <= 0.0:
        return 0.0
    return dcg_at_k(relevances, k) / denom


def reciprocal_rank(relevances: list[float]) -> float:
    for i, rel in enumerate(relevances, start=1):
        if rel > 0:
            return 1.0 / i
    return 0.0


def evaluate_lab_bundle(lab_dir: Path) -> dict[str, Any]:
    results: dict[str, Any] = {}
    for label, rank_path in [
        ("orchestra", lab_dir / "rankings.json"),
        ("drums", lab_dir / "drums" / "rankings.json"),
    ]:
        if not rank_path.exists():
            continue
        data = json.loads(rank_path.read_text())
        labels: list[str] = data["labels"]
        prompts: list[str] = data["prompts"]
        k = len(labels) // 4
        routes_out: dict[str, Any] = {}
        for route_name, rows in data["ranks"].items():
            for split_idx, split_name in [(0, "bare"), (k, "expanded")]:
                ndcgs: list[float] = []
                mrrs: list[float] = []
                top1 = 0
                any4 = 0
                hits4 = 0
                for t in range(k):
                    target = prompts[t]
                    ranked = rows[split_idx + t]
                    rels = [1.0 if labels[i] == target else 0.0 for i in ranked]
                    ideal = [1.0 for y in labels if y == target]
                    ndcgs.append(ndcg_at_k(rels, ideal, 10))
                    mrrs.append(reciprocal_rank(rels))
                    top1 += int(bool(rels and rels[0] > 0))
                    any4 += int(any(r > 0 for r in rels[:4]))
                    hits4 += int(sum(rels[:4]))
                routes_out[f"{route_name}:{split_name}"] = {
                    "top1": top1,
                    "any_at_4": any4,
                    "hits_at_4": hits4,
                    "ndcg_at_10": round(sum(ndcgs) / max(1, len(ndcgs)), 4),
                    "mrr": round(sum(mrrs) / max(1, len(mrrs)), 4),
                }
        results[label] = {
            "covered": int(sum(data["covered"])),
            "total": len(labels),
            "routes": routes_out,
        }

    sim_path = lab_dir / "drums" / "similarity.json"
    drum_rank_path = lab_dir / "drums" / "rankings.json"
    if sim_path.exists() and drum_rank_path.exists():
        labels = json.loads(drum_rank_path.read_text())["labels"]
        sim = json.loads(sim_path.read_text())
        sim_out: dict[str, Any] = {}
        for method, rows in sim.items():
            top1 = 0
            any3 = 0
            hits3 = 0
            for i, row in enumerate(rows):
                target = labels[i]
                top3 = [labels[j] == target for j in row[:3]]
                top1 += int(bool(top3 and top3[0]))
                any3 += int(any(top3))
                hits3 += sum(int(x) for x in top3)
            sim_out[method] = {
                "right_first": top1,
                "any_in_top_3": any3,
                "hits_in_top_3": hits3,
                "total_queries": len(rows),
            }
        results["drum_similarity"] = sim_out

    return results


def main() -> int:
    parser = argparse.ArgumentParser(description="Motif retrieval evaluation report")
    parser.add_argument("--split", default="validation", choices=["development", "validation", "test"])
    parser.add_argument("--lab-dir", default="docs/engineering/lab")
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()

    report = {
        "split": args.split,
        "lab": evaluate_lab_bundle(Path(args.lab_dir)),
    }
    if args.json:
        print(json.dumps(report, indent=2))
    else:
        print(f"Motif Evaluation Report (split={args.split})")
        for section, payload in report["lab"].items():
            print(f"\n[{section}]")
            if "routes" in payload:
                print(f"  coverage: {payload['covered']} / {payload['total']}")
                for route, vals in payload["routes"].items():
                    summary = ", ".join(f"{k}={v}" for k, v in vals.items())
                    print(f"  {route:22s} {summary}")
            else:
                for route, vals in payload.items():
                    summary = ", ".join(f"{k}={v}" for k, v in vals.items())
                    print(f"  {route:22s} {summary}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
