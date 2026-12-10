#!/usr/bin/env python3
"""Bounded animal Core ML preparation and household-separated evaluation.

No analysis-time downloads. `convert` consumes the exact locally prepared weight
and records a package digest. It does not calibrate or enable production identity.
"""
import argparse
from collections import defaultdict
import hashlib
import importlib.metadata
import itertools
import json
import math
from pathlib import Path
import random
import statistics
import subprocess
import sys
import tempfile
import time

MODEL = "BVRA/MegaDescriptor-T-224"
REVISION = "3ea58ff6c6195bc748bb86c111ff40c32bdddcba"
WEIGHT_SHA = "62f53e6335d5f8ea4d764c91b442f8daa5ce7f316d388cc890e06c943218190c"
WEIGHT_BYTES = 204267588
TOOLCHAIN = {"torch": "2.6.0", "timm": "1.0.15", "coremltools": "8.3.0"}


def sha(path):
    digest = hashlib.sha256()
    with Path(path).open("rb") as file:
        for chunk in iter(lambda: file.read(65536), b""):
            digest.update(chunk)
    return digest.hexdigest()


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), allow_nan=False).encode()


def decision_fingerprint(policy):
    decision = {key: policy[key] for key in ("generation", "dimensions", "merge_cosine", "uncertain_cosine", "duplicate_box_iou")}
    decision["version"] = "animal-matching-policy-1"
    return hashlib.sha256(canonical(decision)).hexdigest()


def mean(values):
    return statistics.mean(values) if values else None


def household_macro(values):
    """Each identity has equal weight within its household; households equal weight."""
    homes = defaultdict(list)
    for (home, _identity), value in values.items():
        if value is not None:
            homes[home].append(value)
    return {home: statistics.mean(rows) for home, rows in homes.items()}


def interval(homes):
    if len(homes) < 2:
        return None
    rng = random.Random(1703)
    values = list(homes.values())
    means = sorted(statistics.mean(rng.choices(values, k=len(values))) for _ in range(2000))
    return [means[49], means[1949]]


def evaluate(data):
    if data.get("schema") != "animal-identity-evaluation-1":
        raise ValueError("Unsupported animal evaluation schema")
    if data.get("scope") not in ("engineering", "household_held_out"):
        raise ValueError("Explicit evaluation scope required")
    threshold = data["frozen_merge_cosine"]
    if not math.isfinite(threshold) or not -1 <= threshold <= 1:
        raise ValueError("Invalid frozen threshold")
    development, acceptance = set(data["development_households"]), set(data["acceptance_households"])
    if development & acceptance:
        raise ValueError("Households cross development/acceptance boundary")
    rows = data["occurrences"]
    if len(rows) > 10000 or len({r["id"] for r in rows}) != len(rows):
        raise ValueError("Duplicate or oversized occurrence manifest")
    by_id = {r["id"]: r for r in rows}
    if any(r["household"] not in acceptance for r in rows):
        raise ValueError("Occurrence outside declared acceptance households")
    physical = lambda r: r["scene"] == "physical" and not r.get("reflection", False) and not r.get("duplicate_of")
    identity = lambda r: (r["household"], r["identity"])
    for row in rows:
        if row["scene"] not in ("physical", "depicted", "toy", "unknown", "background"):
            raise ValueError("Invalid annotated scene")
        if physical(row) and not row.get("identity"):
            raise ValueError("Physical animal needs a ground truth identity")
    membership = {}
    for group in data["groups"]:
        for occurrence in group["members"]:
            if occurrence not in by_id or occurrence in membership:
                raise ValueError("Unknown or repeated predicted member")
            if not by_id[occurrence]["detected"]:
                raise ValueError("Missed detector occurrence cannot be predicted member")
            membership[occurrence] = group["id"]
    all_pairs = set()
    for group in data["groups"]:
        all_pairs.update(tuple(sorted(pair)) for pair in itertools.combinations(group["members"], 2))
    correct, violations, background = 0, 0, 0
    identity_pairs = defaultdict(lambda: [0, 0])
    for a, b in all_pairs:
        left, right = by_id[a], by_id[b]
        valid = physical(left) and physical(right)
        good = valid and identity(left) == identity(right)
        correct += int(good)
        same_frame = valid and left["frame"] == right["frame"] and identity(left) != identity(right)
        violations += int(same_frame or not valid)
        background += int(left["scene"] == "background" or right["scene"] == "background")
        for key in {identity(r) for r in (left, right) if physical(r)}:
            identity_pairs[key][0] += int(good)
            identity_pairs[key][1] += 1
    precision_by_home = household_macro({key: good / total for key, (good, total) in identity_pairs.items()})
    precision = correct / len(all_pairs) if all_pairs else None
    recall = defaultdict(list)
    retrieved = defaultdict(list)
    similarities = {}
    for pair in data.get("similarities", []):
        if pair["left"] not in by_id or pair["right"] not in by_id or not math.isfinite(pair["cosine"]) or not -1 <= pair["cosine"] <= 1:
            raise ValueError("Invalid retrieval pair")
        similarities[tuple(sorted((pair["left"], pair["right"])))] = pair["cosine"]
    for query in (r for r in rows if physical(r) and r["role"] == "query"):
        gallery = [r for r in rows if physical(r) and r["role"] == "gallery" and r["day"] != query["day"] and r["background"] != query["background"]]
        targets = [r for r in gallery if identity(r) == identity(query)]
        if not targets:
            continue
        group = membership.get(query["id"])
        attached = group is not None and any(membership.get(r["id"]) == group for r in targets)
        # An impure cluster is not a correct accepted attachment.
        pure = group is not None and all(physical(r) and identity(r) == identity(query) for r in rows if membership.get(r["id"]) == group)
        recall[identity(query)].append(int(query["detected"] and attached and pure))
        if query["detected"]:
            ranked = [(similarities[tuple(sorted((query["id"], r["id"])))], r["id"], r) for r in gallery if r["detected"] and tuple(sorted((query["id"], r["id"]))) in similarities]
            if ranked:
                best = sorted(ranked, key=lambda r: (-r[0], r[1]))[0][2]
                retrieved[identity(query)].append(int(identity(best) == identity(query)))
    recall_by_home = household_macro({key: mean(value) for key, value in recall.items()})
    retrieval_by_home = household_macro({key: mean(value) for key, value in retrieved.items()})
    fragments = defaultdict(set)
    for row in rows:
        if physical(row):
            fragments[identity(row)].add(membership.get(row["id"], "unattached:" + row["id"]))
    fragmentation = household_macro({key: len(groups) for key, groups in fragments.items()})
    macro_precision, macro_recall = mean(list(precision_by_home.values())), mean(list(recall_by_home.values()))
    passed = (data["scope"] == "household_held_out" and bool(development) and bool(acceptance)
              and data.get("development_manifest") != data.get("acceptance_manifest")
              and bool(data.get("development_manifest")) and bool(data.get("acceptance_manifest"))
              and len(data.get("generation", "")) == 64 and len(data.get("policy_fingerprint", "")) == 64
              and bool(all_pairs) and correct > 0 and precision >= .99
              and macro_precision is not None and macro_precision >= .99
              and macro_recall is not None and macro_recall >= .8 and violations == 0 and background == 0)
    return {"schema": "animal-identity-score-1", "scope": data["scope"], "passed": passed,
            "accepted_pairs": len(all_pairs), "correct_pairs": correct,
            "pairwise_merge_precision": precision, "household_macro_precision": macro_precision,
            "accepted_cross_day_attachment_recall": macro_recall,
            "matcher_only_retrieval_at_1": mean(list(retrieval_by_home.values())),
            "identity_fragment_count_macro": mean(list(fragmentation.values())),
            "constraint_violations": violations, "background_false_links": background,
            "independent_identities": len(fragments), "households": len(acceptance),
            "eligible_cross_day_identities": len(recall), "eligible_cross_day_queries": sum(map(len, recall.values())),
            "precision_household_bootstrap_95": interval(precision_by_home),
            "recall_household_bootstrap_95": interval(recall_by_home),
            "recall_by_household": recall_by_home,
            "detection_misses": sum(physical(r) and not r["detected"] for r in rows),
            "threshold": threshold, "generation": data.get("generation"),
            "limitations": ["Engineering scope cannot pass empirical acceptance.", "Intervals resample households; few households remain uncertain.", "Matching threshold must be frozen before held-out scoring."]}


def convert(weight, output, crop):
    weight, output = Path(weight), Path(output)
    if weight.stat().st_size != WEIGHT_BYTES or sha(weight) != WEIGHT_SHA:
        raise ValueError("Expected the frozen MegaDescriptor-T-224 weight")
    if output.exists():
        raise ValueError("Use a new output directory; converted generations are immutable")
    for module, version in TOOLCHAIN.items():
        if importlib.metadata.version(module) != version:
            raise ValueError("Conversion requires %s==%s" % (module, version))
    import torch
    import timm
    import coremltools as ct
    from timm.models.swin_transformer import checkpoint_filter_fn
    # Never load arbitrary Python pickles or fetch pretrained fallback weights.
    model = timm.create_model("swin_tiny_patch4_window7_224", pretrained=False, num_classes=0)
    state = torch.load(str(weight), map_location="cpu", weights_only=True)
    # The pinned published file wraps an older timm checkpoint under `model`.
    # Use the pinned upstream converter for downsample names and derived buffers;
    # strict loading still rejects missing or unexpected trained parameters.
    model.load_state_dict(checkpoint_filter_fn(state, model), strict=True)
    model.eval()

    class Normalized(torch.nn.Module):
        def __init__(self, backbone):
            super().__init__()
            self.backbone = backbone
            self.register_buffer("mean", torch.tensor([.485, .456, .406]).reshape(1, 3, 1, 1))
            self.register_buffer("std", torch.tensor([.229, .224, .225]).reshape(1, 3, 1, 1))

        def forward(self, pixels):
            return self.backbone((pixels - self.mean) / self.std)

    wrapped = Normalized(model).eval()
    torch.manual_seed(1703)
    sample = torch.rand(1, 3, 224, 224)
    with torch.no_grad():
        expected = wrapped(sample)
        if expected.ndim != 2 or expected.shape[0] != 1 or not torch.isfinite(expected).all():
            raise ValueError("Unexpected backbone embedding output")
        traced = torch.jit.trace(wrapped, sample)
    converted = ct.convert(traced, inputs=[ct.ImageType(name="image", shape=sample.shape, scale=1 / 255.)],
                           outputs=[ct.TensorType(name="embedding")], convert_to="mlprogram",
                           minimum_deployment_target=ct.target.macOS15, compute_precision=ct.precision.FLOAT32)
    output.mkdir(parents=True)
    package = output / "animal.mlpackage"
    converted.save(str(package))
    manifest = {"version": "animal-embedding-coreml-1", "model_id": MODEL, "revision": REVISION,
                "source_weight_sha256": WEIGHT_SHA, "license": "CC-BY-NC-4.0", "crop": crop,
                "preprocessing": "rgb-224-scale-fill-imagenet-model-normalization-1",
                "dimensions": int(expected.shape[1]), "input_name": "image", "output_name": "embedding",
                "package": "animal.mlpackage", "files": [{"path": str(p.relative_to(output)), "sha256": sha(p), "bytes": p.stat().st_size} for p in sorted(package.rglob("*")) if p.is_file()]}
    (output / "manifest.json").write_bytes(canonical(manifest))
    report = {"toolchain": {d.metadata["Name"]: d.version for d in importlib.metadata.distributions()},
              "generation": sha(output / "manifest.json"), "production_ready": False,
              "remaining_gates": ["Source/native numeric parity", "Licensed positive animal crops", "Head or mask provider where applicable", "Household-held-out calibration and acceptance", "macOS 15 packaged runtime and aggregate memory"]}
    (output / "conversion.json").write_bytes(canonical(report))
    return report


def parity(weight, manifest_path, worker, image_path, output):
    """Source/native vector check on identical 224px rasters; no accuracy score."""
    import numpy as np
    import torch
    import timm
    from timm.models.swin_transformer import checkpoint_filter_fn
    from PIL import Image
    import resource
    import select
    if sha(weight) != WEIGHT_SHA:
        raise ValueError("Unpinned source weight")
    manifest_path = Path(manifest_path).resolve()
    manifest = json.loads(manifest_path.read_text())
    model = timm.create_model("swin_tiny_patch4_window7_224", pretrained=False, num_classes=0)
    model.load_state_dict(checkpoint_filter_fn(torch.load(weight, map_location="cpu", weights_only=True), model), strict=True)
    model.eval()
    generator = np.random.default_rng(1703)
    rasters = [("black", np.zeros((224, 224, 3), dtype=np.uint8)),
               ("gradient", np.broadcast_to(np.arange(224, dtype=np.uint8)[None, :, None], (224, 224, 3)).copy()),
               ("noise", generator.integers(0, 256, (224, 224, 3), dtype=np.uint8))]
    if image_path:
        rasters.append(("licensed_positive", np.asarray(Image.open(image_path).convert("RGB").resize((224, 224), Image.Resampling.BICUBIC))))
    proc = subprocess.Popen([str(Path(worker).resolve())], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)

    def receive():
        if not select.select([proc.stdout], [], [], 90)[0]:
            raise RuntimeError("Native embedding exceeded 90-second deadline")
        line = proc.stdout.readline()
        if not line:
            raise RuntimeError("Native embedding worker exited")
        value = json.loads(line)
        if "error" in value:
            raise RuntimeError(value["error"])
        return value

    report = {"schema": "animal-embedding-parity-1", "generation": sha(manifest_path),
              "crop": manifest["crop"], "scope": "engineering", "production_ready": False,
              "input_policy": "identical prepared RGB224 rasters; source crop/resize quality not evaluated",
              "samples": [], "positive_source_sha256": sha(image_path) if image_path else None}
    try:
        receive()
        with tempfile.TemporaryDirectory(prefix="atlas-animal-parity-") as temp:
            for name, raster in rasters:
                path = Path(temp) / (name + ".png")
                Image.fromarray(raster).save(path)
                pixels = torch.from_numpy(raster.copy()).permute(2, 0, 1).unsqueeze(0).float() / 255.
                with torch.no_grad():
                    expected = model((pixels - torch.tensor([.485, .456, .406]).reshape(1, 3, 1, 1)) / torch.tensor([.229, .224, .225]).reshape(1, 3, 1, 1)).numpy().reshape(-1)
                expected = expected / np.linalg.norm(expected)
                request = {"operation": "animal-embed", "path": str(path), "source_hash": sha(path),
                           "orientation_policy": "exif-once", "animal_manifest": str(manifest_path),
                           "animal_generation": sha(manifest_path), "regions": [{"id": name, "box": [0, 0, 1, 1]}]}
                started = time.monotonic()
                proc.stdin.write(json.dumps(request) + "\n")
                proc.stdin.flush()
                response = receive()
                elapsed = time.monotonic() - started
                if response.get("status") == "unavailable":
                    report.update(status="unavailable", reason=response["reason"])
                    break
                actual = np.asarray(response["embeddings"][0]["vector"])
                if actual.shape != expected.shape or not np.isfinite(actual).all():
                    raise ValueError("Invalid native vector")
                report["samples"].append({"name": name, "source_sha256": sha(path), "dimensions": len(actual),
                    "cosine": float(np.dot(expected, actual)), "max_absolute_error": float(np.max(np.abs(expected - actual))),
                    "native_wall_seconds": elapsed})
            if image_path:
                original = Path(image_path).resolve()
                proc.stdin.write(json.dumps({"operation": "scout-multistage", "path": str(original), "source_hash": sha(original), "protocol": "atlas-native-multistage-1", "orientation_policy": "exif-once", "stages": ["animals"]}) + "\n")
                proc.stdin.flush()
                detected = receive()
                report["positive_detection"] = detected["stages"]["animals"]
                for row in report["positive_detection"].get("payload", {}).get("animals", []):
                    row.pop("thumbnail", None)
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
        proc.stdin.close()
        proc.stdout.close()
        report["native_stderr"] = proc.stderr.read()[-4000:]
        proc.stderr.close()
    report["python_peak_rss_bytes"] = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
    report["native_peak_rss_bytes"] = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss
    report["memory_note"] = "Process peak RSS on macOS; peaks are not simultaneous aggregate app memory."
    Path(output).write_bytes(canonical(report))
    return report


def freeze_policy(manifest_path, development, merge, uncertain, duplicate, output):
    manifest = json.loads(Path(manifest_path).read_text())
    data = json.loads(Path(development).read_text())
    if not -1 <= uncertain <= merge <= 1 or not 0 < duplicate <= 1:
        raise ValueError("Invalid explicitly supplied development thresholds")
    policy = {"generation": sha(manifest_path), "dimensions": manifest["dimensions"],
              "merge_cosine": merge, "uncertain_cosine": uncertain, "duplicate_box_iou": duplicate,
              "acceptance": {"scope": "engineering", "development_manifest": sha(development),
                  "acceptance_manifest": "", "development_households": sorted({r["household"] for r in data["occurrences"]}),
                  "acceptance_households": [], "independent_identities": 0, "accepted_links": 0,
                  "pairwise_merge_precision": 0, "cross_day_attachment_recall": 0,
                  "constraint_violations": 0, "background_false_links": 0}}
    policy["acceptance"]["generation"] = policy["generation"]
    policy["acceptance"]["decision_fingerprint"] = decision_fingerprint(policy)
    with Path(output).open("xb") as file:
        file.write(canonical(policy))
    return {"frozen_policy_sha256": sha(output), "decision_fingerprint": decision_fingerprint(policy), "production_ready": False}


def accept_policy(policy_path, acceptance_path, output):
    policy = json.loads(Path(policy_path).read_text())
    data = json.loads(Path(acceptance_path).read_text())
    if data["policy_fingerprint"] != decision_fingerprint(policy) or data["generation"] != policy["generation"] or data["frozen_merge_cosine"] != policy["merge_cosine"]:
        raise ValueError("Acceptance does not match frozen development policy")
    if set(data["development_households"]) != set(policy["acceptance"]["development_households"]) or data["development_manifest"] != policy["acceptance"]["development_manifest"]:
        raise ValueError("Acceptance changed development provenance")
    score = evaluate(data)
    if not score["passed"]:
        raise ValueError("Animal identity acceptance gate did not pass")
    policy["acceptance"].update(scope="household_held_out", acceptance_manifest=sha(acceptance_path),
        acceptance_households=sorted(data["acceptance_households"]), independent_identities=score["independent_identities"],
        accepted_links=score["accepted_pairs"], pairwise_merge_precision=min(score["pairwise_merge_precision"], score["household_macro_precision"]),
        cross_day_attachment_recall=score["accepted_cross_day_attachment_recall"],
        constraint_violations=score["constraint_violations"], background_false_links=score["background_false_links"])
    with Path(output).open("xb") as file:
        file.write(canonical(policy))
    return {"accepted_policy_sha256": sha(output), "score": score}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    score = commands.add_parser("score")
    score.add_argument("manifest", type=Path)
    prepare = commands.add_parser("convert")
    prepare.add_argument("--weight", required=True, type=Path)
    prepare.add_argument("--output", required=True, type=Path)
    prepare.add_argument("--crop", required=True, choices=["body", "head", "masked_body"])
    compare = commands.add_parser("parity")
    compare.add_argument("--weight", required=True)
    compare.add_argument("--manifest", required=True)
    compare.add_argument("--worker", required=True)
    compare.add_argument("--image")
    compare.add_argument("--output", required=True)
    freeze = commands.add_parser("freeze-policy")
    freeze.add_argument("--manifest", required=True)
    freeze.add_argument("--development", required=True)
    freeze.add_argument("--merge-cosine", type=float, required=True)
    freeze.add_argument("--uncertain-cosine", type=float, required=True)
    freeze.add_argument("--duplicate-box-iou", type=float, required=True)
    freeze.add_argument("--output", required=True)
    accept = commands.add_parser("accept-policy")
    accept.add_argument("--policy", required=True)
    accept.add_argument("--acceptance", required=True)
    accept.add_argument("--output", required=True)
    commands.add_parser("probe")
    args = parser.parse_args()
    if args.command == "score":
        result = evaluate(json.loads(args.manifest.read_text()))
    elif args.command == "convert":
        result = convert(args.weight, args.output, args.crop)
    elif args.command == "parity":
        result = parity(args.weight, args.manifest, args.worker, args.image, args.output)
    elif args.command == "freeze-policy":
        result = freeze_policy(args.manifest, args.development, args.merge_cosine, args.uncertain_cosine, args.duplicate_box_iou, args.output)
    elif args.command == "accept-policy":
        result = accept_policy(args.policy, args.acceptance, args.output)
    else:
        result = {"weight": {"model": MODEL, "revision": REVISION, "sha256": WEIGHT_SHA, "bytes": WEIGHT_BYTES}, "toolchain": {name: {"required": version, "installed": installed(name)} for name, version in TOOLCHAIN.items()}, "production_ready": False}
    print(json.dumps(result, indent=2, allow_nan=False))


def installed(name):
    try:
        return importlib.metadata.version(name)
    except importlib.metadata.PackageNotFoundError:
        return None


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, KeyError, importlib.metadata.PackageNotFoundError) as error:
        print(str(error), file=sys.stderr)
        sys.exit(2)
