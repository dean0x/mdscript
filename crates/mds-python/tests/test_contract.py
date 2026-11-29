"""Result shape, invariants, and frozen/eq semantics (AC-C2..C5)."""

from __future__ import annotations

import inspect
import json
import re
from pathlib import Path

import pytest

import markdown_script as m

MD = m.compile("Hello {{name}}!\n", vars={"name": "Alice"})
MSG = m.compile("@message user:\nHi\n@end\n")
LR = m.lint("---\nunused_key: value\n---\nHello!\n")


# ── C2: CompileResult members + frozen ──────────────────────────────────────────


def test_c2_compile_result_members_markdown() -> None:
    assert MD.kind == "markdown"
    assert isinstance(MD.output, str)
    assert MD.messages is None
    assert isinstance(MD.warnings, list)
    assert isinstance(MD.dependencies, list)


def test_c2_compile_result_members_messages() -> None:
    assert MSG.kind == "messages"
    assert MSG.output is None
    assert isinstance(MSG.messages, list)
    assert all(isinstance(x, m.Message) for x in MSG.messages)


def test_c2_frozen_getter_assignment_raises() -> None:
    with pytest.raises(AttributeError):
        MD.kind = "messages"  # type: ignore[misc]
    with pytest.raises(AttributeError):
        MD.output = "x"  # type: ignore[misc]


def test_c2_frozen_no_new_attributes() -> None:
    with pytest.raises(AttributeError):
        MD.bogus = 1  # type: ignore[attr-defined]


# ── C3: Message / CheckResult / Span typed ──────────────────────────────────────


def test_c3_message_typed() -> None:
    msg = MSG.messages[0]  # type: ignore[index]
    assert isinstance(msg.role, str) and msg.role == "user"
    assert isinstance(msg.content, str)
    with pytest.raises(AttributeError):
        msg.role = "system"  # type: ignore[misc]


def test_c3_check_result_typed() -> None:
    cr = m.check("Hi\n")
    assert isinstance(cr.warnings, list)
    with pytest.raises(AttributeError):
        cr.warnings = []  # type: ignore[misc]


def test_c3_span_typed() -> None:
    sp = m.Span(3, 5, 1, 4)
    assert (sp.offset, sp.length, sp.line, sp.column) == (3, 5, 1, 4)
    sp2 = m.Span(0, 1)  # line/column default to None
    assert sp2.line is None and sp2.column is None


# ── C4: to_dict()/to_json() byte-identical to canonical; inactive key absent ─────


def test_c4_markdown_to_dict_canonical() -> None:
    # to_dict() always includes "sourceMap" as None (Python-idiomatic always-present).
    # to_json() omits the key (canonical wire format). See CompileResult.to_dict docs.
    assert MD.to_dict() == {
        "kind": "markdown",
        "output": "Hello Alice!\n",
        "warnings": [],
        "dependencies": [],
        "sourceMap": None,
    }
    assert "messages" not in MD.to_dict()


def test_c4_messages_to_dict_canonical() -> None:
    d = MSG.to_dict()
    assert d["kind"] == "messages"
    assert "output" not in d
    assert d["messages"] == [{"role": "user", "content": "Hi"}]  # content is trimmed
    # sourceMap is always present in to_dict() even for messages results.
    assert "sourceMap" in d
    assert d["sourceMap"] is None


def test_c4_to_json_matches_to_dict() -> None:
    # Deliberate asymmetry: to_dict() includes "sourceMap": None (Python-idiomatic);
    # to_json() omits the key when absent (canonical wire format shared with other surfaces).
    # Verify this documented difference rather than asserting equality.
    for r in (MD, MSG):
        from_json = json.loads(r.to_json())
        d = r.to_dict()
        # The wire JSON matches to_dict() after stripping null sourceMap.
        d_without_null_sm = {
            k: v for k, v in d.items() if not (k == "sourceMap" and v is None)
        }
        assert from_json == d_without_null_sm


def test_c4_check_to_dict_json() -> None:
    cr = m.check("Hi\n")
    assert cr.to_dict() == {"warnings": []}
    assert json.loads(cr.to_json()) == {"warnings": []}


def test_c4_span_message_to_dict_json() -> None:
    sp = m.Span(3, 5, 1, 4)
    assert sp.to_dict() == {"offset": 3, "length": 5, "line": 1, "column": 4}
    assert json.loads(sp.to_json()) == sp.to_dict()
    msg = m.Message("user", "hi")
    assert msg.to_dict() == {"role": "user", "content": "hi"}
    assert json.loads(msg.to_json()) == msg.to_dict()


# ── C5: single backing store invariant ──────────────────────────────────────────


def test_c5_single_backing_store() -> None:
    # Every typed getter reads from the same canonical value that to_dict() returns.
    d = MD.to_dict()
    assert MD.kind == d["kind"]
    assert MD.output == d["output"]
    assert MD.warnings == d["warnings"]
    assert MD.dependencies == d["dependencies"]
    dm = MSG.to_dict()
    assert [{"role": x.role, "content": x.content} for x in MSG.messages] == dm[  # type: ignore[union-attr]
        "messages"
    ]


def test_c5_to_dict_returns_independent_copies() -> None:
    # Mutating a returned dict must not corrupt the frozen backing store.
    d = MD.to_dict()
    d["warnings"].append("mutated")
    assert MD.warnings == []


# ── repr / eq ───────────────────────────────────────────────────────────────────


def test_repr_is_informative() -> None:
    assert "CompileResult(kind='markdown'" in repr(MD)
    assert "CompileResult(kind='messages'" in repr(MSG)
    assert repr(m.Span(1, 2, 3, 4)) == "Span(offset=1, length=2, line=3, column=4)"
    assert repr(m.Span(1, 2)) == "Span(offset=1, length=2, line=None, column=None)"


def test_eq_is_wire_equality() -> None:
    assert m.compile("Hi\n") == m.compile("Hi\n")
    assert m.compile("Hi\n") != m.compile("Bye\n")
    assert m.compile("Hi\n") != m.check("Hi\n")  # different types
    assert m.compile("Hi\n") != "Hi\n"  # non-result compares unequal, no error
    assert m.Span(1, 2, 3, 4) == m.Span(1, 2, 3, 4)
    assert m.Message("u", "c") == m.Message("u", "c")
    assert m.Message("u", "c") != m.Message("u", "d")


def test_unhashable() -> None:
    for obj in (MD, MSG, LR, m.check("Hi\n"), m.Span(1, 2, 3, 4), m.Message("u", "c")):
        with pytest.raises(TypeError):
            hash(obj)


def test_lint_result_frozen() -> None:
    with pytest.raises(AttributeError):
        LR.version = 2  # type: ignore[misc]
    with pytest.raises(AttributeError):
        LR.truncated = True  # type: ignore[misc]


# ── TP-122: network and its keys hold one order ─────────────────────────────────

# The network keys of the JavaScript surfaces (napi, WASM and the wrapper), in the order
# of their known-key lists. Python spells each key in snake case. Python has no repeated
# build, so it has no key for the mark of a repeated build or for its separate grant.
JS_NETWORK_KEYS = [
    "allow",
    "allowImports",
    "secrets",
    "runKey",
    "allowMethods",
    "repeatedBuild",
    "allowRepeatedMethods",
    "strictOrigins",
]
JS_REPEATED_BUILD_KEYS = ["repeatedBuild", "allowRepeatedMethods"]
PYTHON_NETWORK_KEYS = [
    "allow",
    "allow_imports",
    "secrets",
    "run_key",
    "allow_methods",
    "strict_origins",
]


def keyword_names(fn: object) -> list[str]:
    """The keyword-only parameter names of a binding function, in signature order."""
    return [
        p.name
        for p in inspect.signature(fn).parameters.values()  # type: ignore[arg-type]
        if p.kind is inspect.Parameter.KEYWORD_ONLY
    ]


def recognised_keys(fn: object, network: dict[str, object]) -> list[str]:
    """The key list of the unknown-key message for the network option ``network``."""
    with pytest.raises(m.MdsError) as info:
        fn(network=network)  # type: ignore[operator]
    assert info.value.code == "mds::invalid_options"
    message = info.value.message
    assert message.startswith('invalid options: network: unknown option key "extra"')
    return message.split("recognised keys are: ", 1)[1].split(", ")


def test_tp122_the_compile_functions_take_network_after_the_input_options() -> None:
    assert keyword_names(m.compile) == [
        "vars",
        "base_path",
        "network",
        "source_map",
        "sources_content",
    ]
    assert keyword_names(m.compile_file) == ["vars", "network", "source_map", "sources_content"]
    assert keyword_names(m.compile_virtual) == ["vars", "network", "source_map", "sources_content"]
    # compile_step takes the keywords of compile and the state after network.
    assert keyword_names(m.compile_step) == [
        "vars",
        "base_path",
        "network",
        "state",
        "source_map",
        "sources_content",
    ]


def test_tp122_the_network_keys_are_the_javascript_keys_in_snake_case() -> None:
    snake = [
        re.sub(r"[A-Z]", lambda c: "_" + c.group().lower(), key)
        for key in JS_NETWORK_KEYS
        if key not in JS_REPEATED_BUILD_KEYS
    ]
    assert snake == PYTHON_NETWORK_KEYS
    extra = {"allow": ["a.example"], "extra": 1}
    step = recognised_keys(lambda **kw: m.compile_step("Hi\n", **kw), extra)
    assert step == PYTHON_NETWORK_KEYS
    # The loop drivers make their own run key, so their list has no run key.
    driver_keys = [key for key in PYTHON_NETWORK_KEYS if key != "run_key"]
    for fn in (
        lambda **kw: m.compile("Hi\n", **kw),
        lambda **kw: m.compile_virtual({"main.mds": "Hi\n"}, "main.mds", **kw),
    ):
        assert recognised_keys(fn, extra) == driver_keys


def test_tp122_check_lint_and_scan_refuse_the_network_keyword(tmp_path: Path) -> None:
    path = tmp_path / "main.mds"
    path.write_bytes(b"Hi\n")
    modules = {"main.mds": "Hi\n"}
    calls = [
        ("check", lambda **kw: m.check("Hi\n", **kw)),
        ("check_file", lambda **kw: m.check_file(path, **kw)),
        ("check_virtual", lambda **kw: m.check_virtual(modules, "main.mds", **kw)),
        ("lint", lambda **kw: m.lint("Hi\n", **kw)),
        ("lint_file", lambda **kw: m.lint_file(path, **kw)),
        ("lint_virtual", lambda **kw: m.lint_virtual(modules, "main.mds", **kw)),
        ("scan_imports", lambda **kw: m.scan_imports("Hi\n", **kw)),
    ]
    for name, call in calls:
        with pytest.raises(TypeError) as info:
            call(network={"allow": ["a.example"]})
        assert str(info.value) == f"{name}() got an unexpected keyword argument 'network'"
        # Control: the same call with no network keyword runs.
        call()
