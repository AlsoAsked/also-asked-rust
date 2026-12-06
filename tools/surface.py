"""Write the crate's exported names in the names check's format (conformance/tools/surface.py).

Usage:
    python3 tools/surface.py <rustdoc.json> <Cargo.toml> > surface.json

Reads the rustdoc JSON of the library (`cargo +nightly rustdoc --lib --all-features -- -Z unstable-options
--output-format json`) and lists every public item reachable from the crate root: structs, enums, traits, free
functions, constants and modules, with their public fields, enum variants, inherent methods, associated constants
and trait methods, and each method's parameters as arguments. Trait impls (Debug, Display, From, IntoFuture,
Stream) aren't names and are left out. The Cargo features other than `default` are listed as `feature` entries.
Standard library only.
"""

from __future__ import annotations

import json
import sys
import tomllib
from pathlib import Path
from typing import Any

CRATE = "alsoasked"
TOP_KINDS = {
    "struct": "struct",
    "enum": "enum",
    "trait": "trait",
    "function": "free function",
    "constant": "constant",
    "module": "module",
}


class Extractor:
    """Walks the rustdoc JSON index from the crate root."""

    def __init__(self, doc: dict[str, Any]) -> None:
        """Index the document."""
        self.index: dict[str, Any] = doc["index"]
        self.root = str(doc["root"])
        self.entries: list[dict[str, Any]] = []
        self.seen: set[tuple[tuple[str, ...], str]] = set()

    def item(self, item_id: int | str) -> dict[str, Any] | None:
        """Return a local item by ID, or None for an item of another crate."""
        return self.index.get(str(item_id))

    def add(self, owner: list[str], symbol: str, kind: str) -> None:
        """Record one entry once."""
        key = (tuple(owner), symbol)
        if key not in self.seen:
            self.seen.add(key)
            self.entries.append({"owner": owner, "symbol": symbol, "kind": kind})

    @staticmethod
    def public(item: dict[str, Any]) -> bool:
        """Whether rustdoc shows the item as `pub`."""
        return item.get("visibility") == "public"

    def walk_module(self, module_id: str, path: str) -> None:
        """List a module's public items."""
        module = self.item(module_id)
        assert module is not None
        for child_id in module["inner"]["module"]["items"]:
            child = self.item(child_id)
            if child is None or not self.public(child):
                continue
            inner = child["inner"]
            if "use" in inner:
                target = self.item(inner["use"]["id"]) if inner["use"]["id"] is not None else None
                if target is not None:
                    self.top(target, f"{path}::{inner['use']['name']}")
            else:
                self.top(child, f"{path}::{child['name']}")

    def top(self, item: dict[str, Any], path: str) -> None:
        """List a top-level item and its members."""
        kind = next(iter(item["inner"]))
        if kind not in TOP_KINDS:
            return
        self.add([], path, TOP_KINDS[kind])
        if kind == "module":
            self.walk_module(str(item["id"]), path)
        elif kind == "function":
            self.arguments([path], item)
        elif kind == "struct":
            plain = item["inner"]["struct"]["kind"].get("plain")
            for field_id in plain["fields"] if plain else []:
                field = self.item(field_id)
                if field is not None and self.public(field):
                    self.add([path], field["name"], "field")
            self.impls(item["inner"]["struct"]["impls"], path)
        elif kind == "enum":
            for variant_id in item["inner"]["enum"]["variants"]:
                variant = self.item(variant_id)
                if variant is not None:
                    self.add([path], variant["name"], "enum variant")
            self.impls(item["inner"]["enum"]["impls"], path)
        elif kind == "trait":
            for member_id in item["inner"]["trait"]["items"]:
                self.member(self.item(member_id), path)

    def impls(self, impl_ids: list[int], path: str) -> None:
        """List the public members of a type's inherent impls."""
        for impl_id in impl_ids:
            block = self.item(impl_id)
            if block is None or block["inner"]["impl"]["trait"] is not None:
                continue
            for member_id in block["inner"]["impl"]["items"]:
                member = self.item(member_id)
                if member is not None and self.public(member):
                    self.member(member, path)

    def member(self, member: dict[str, Any] | None, path: str) -> None:
        """List one method or associated constant."""
        if member is None:
            return
        inner = member["inner"]
        if "function" in inner:
            inputs = inner["function"]["sig"]["inputs"]
            takes_self = bool(inputs) and inputs[0][0] == "self"
            self.add([path], member["name"], "method" if takes_self else "static method")
            self.arguments([path, member["name"]], member)
        elif "assoc_const" in inner:
            self.add([path], member["name"], "constant")

    def arguments(self, owner: list[str], function: dict[str, Any]) -> None:
        """List a function's parameters, other than `self`, as arguments."""
        for name, _ in function["inner"]["function"]["sig"]["inputs"]:
            if name != "self":
                self.add(owner, name, "parameter")


def main(argv: list[str]) -> int:
    """Print the surface file."""
    doc = json.loads(Path(argv[1]).read_text(encoding="utf-8"))
    manifest = tomllib.loads(Path(argv[2]).read_text(encoding="utf-8"))
    extractor = Extractor(doc)
    extractor.walk_module(extractor.root, CRATE)
    for feature in sorted(manifest.get("features", {})):
        if feature != "default":
            extractor.add([], feature, "feature")
    surface = {"language": "rust", "entries": extractor.entries, "parents": {}}
    sys.stdout.write(json.dumps(surface, indent=2) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
