"""Seed/key helpers backed by the embedded native can_utils module."""

import can_utils


def compute_key(seed, level, variant=""):
    """Derive a deterministic example key, truncated to the seed length."""
    material = list(seed)
    material.append(level & 0xFF)
    material.extend(list(variant.encode("utf-8")))
    digest = can_utils.sha256(material)
    return bytes(list(digest)[:len(seed)])


def generate_key(seed, level, variant=""):
    """SeedKey-provider entry point; the engine requires a bytes result."""
    return compute_key(seed, level, variant)
