"""URL data entries in the Python binding (#405): ``compile_step`` and the ``network``
keyword of ``compile``, ``compile_file`` and ``compile_virtual``.

Every listener is a socket on 127.0.0.1:0 in a thread of this process, and no test
reaches another host. Each thread that a test starts stops in a ``finally`` block, and
each wait has a fixed bound.

A test that plants a secret value or a run key keeps each outcome of its calls (a result
or an error), checks that the planted value is absent from every text of them first,
with a fixed message, and only then asserts on the outcomes.

``crates/mds-napi/__test__/fixtures/step-core.json`` is the output of the core for fixed
inputs; the Rust test ``the_step_fixture_is_the_core_output`` (crates/mds-napi/src/net.rs)
builds it from the core types. A comparison with it compares this binding with the core.
"""

from __future__ import annotations

import base64
import json
import pathlib
import socket
import threading
import time
import traceback
from collections.abc import Callable
from typing import Any

import pytest

import markdown_script as m

HERE = pathlib.Path(__file__).parent
REPO_ROOT = HERE.parents[2]

# The output of the core for the inputs of the file.
CORE = json.loads(
    (REPO_ROOT / "crates/mds-napi/__test__/fixtures/step-core.json").read_bytes()
)
# The shared encoder vector file of the Rust, napi, Python and WASM step tests.
VECTORS = json.loads(
    (REPO_ROOT / "crates/mds-core/tests/fixtures/encode-vectors.json").read_bytes()
)

# The run key of every step test.
RUN_KEY: str = CORE["inputs"]["runKey"]
# The planted secret value of the secret TOKEN. The ID of a secret request depends on the
# value, so a comparison with the fixture uses the value of the fixture.
PLANTED: str = CORE["inputs"]["secretValue"]

START: dict[str, Any] = {"responses": {}}

# Two URL entries of one level.
TWO = "---\ndata:\n  a: https://a.example/a\n  b: https://b.example/b\n---\n{{a.n}}{{b.n}}\n"

# The network keys of a step function and of a loop driver, in their order. Python has
# no repeated build, so it has no key for the mark or its separate grant.
STEP_KEYS = "allow, allow_imports, secrets, run_key, allow_methods, strict_origins"
DRIVER_KEYS = "allow, allow_imports, secrets, allow_methods, strict_origins"

# The planted body marker of the body tests. It comes from ``vars``, never from the
# source, so a source text in a message can not show it.
BODY_MARKER = "planted-python-body-marker"


def entry(url: str) -> str:
    """One URL entry ``a`` at ``url`` in the map form (an ``http`` URL needs it)."""
    return f'---\ndata:\n  a:\n    url: "{url}"\n---\n{{{{a.n}}}}\n'


def post_entry(url: str) -> str:
    """One POST entry ``a`` at ``url`` whose JSON body holds the runtime variable ``v``."""
    return (
        f'---\ndata:\n  a:\n    url: "{url}"\n    method: POST\n'
        "    body: {v: '{{v}}'}\n---\n{{a.n}}\n"
    )


def delete_entry(url: str) -> str:
    """One DELETE entry ``a`` at ``url`` with no body."""
    return f'---\ndata:\n  a:\n    url: "{url}"\n    method: DELETE\n---\n{{{{a.n}}}}\n'


def step_net(allow: list[str], **extra: Any) -> dict[str, Any]:
    """The ``network`` option of ``compile_step``: the allow list and the run key."""
    return {"allow": allow, "run_key": RUN_KEY, **extra}


def ok(text: str) -> dict[str, Any]:
    """An HTTP 200 answer of the state form with the body ``text``."""
    return {"status": 200, "headers": [], "body": base64.b64encode(text.encode()).decode()}


def answer_each(step: m.Step, response: dict[str, Any]) -> dict[str, Any]:
    """The state that answers each request of the need step ``step`` with ``response``."""
    return {"responses": {request.id: response for request in step.requests}}


def raised(fn: Callable[[], object]) -> m.MdsError:
    """The ``MdsError`` that ``fn`` raises."""
    with pytest.raises(m.MdsError) as info:
        fn()
    return info.value


def assert_options_error(fn: Callable[[], object], message: str) -> None:
    """Assert that ``fn`` raises ``mds::invalid_options`` with exactly ``message``."""
    err = raised(fn)
    assert err.code == "mds::invalid_options"
    assert err.message == message


def error_form(err: m.MdsError) -> dict[str, Any]:
    """The code, the message and the help of an error, as the fixture holds them."""
    return {"code": err.code, "message": err.message, "help": err.help}


def with_port(core: dict[str, Any], port: int) -> dict[str, Any]:
    """An error of the fixture, with the origin of a listener in its message."""
    return {**core, "message": core["message"].replace("127.0.0.1:9", f"127.0.0.1:{port}")}


def refusal(kind: str, port: int) -> dict[str, Any]:
    """The error of the core for a failure kind, with the origin of a listener."""
    return with_port(CORE["outputs"]["refusals"][kind], port)


def request_form(request: m.Request) -> dict[str, Any]:
    """The need form of a request from its getters, in the key order of the core."""
    headers = []
    for header in request.headers:
        if header.secret is None:
            headers.append({"name": header.name, "value": header.value})
        else:
            headers.append({"name": header.name, "prefix": header.prefix, "secret": header.secret})
    return {
        "headers": headers,
        "id": request.id,
        "method": request.method,
        "origin": request.origin,
        "template": request.template,
        "url": request.url,
    }


def project(root: pathlib.Path, files: dict[str, str]) -> pathlib.Path:
    """Write ``files`` below ``root`` with a ``.mdsroot`` marker, and return ``root``."""
    (root / ".mdsroot").write_bytes(b"")
    for name, text in files.items():
        # write_bytes keeps LF line ends on every OS.
        (root / name).write_bytes(text.encode("utf-8"))
    return root


def outcome(fn: Callable[[], object]) -> object:
    """The result of ``fn``, or the error that it raises. The caller scans it first."""
    try:
        return fn()
    except Exception as err:  # every outcome is scanned before an assertion reads it
        return err


def texts(value: object) -> list[str]:
    """Every text that a host can show of an outcome."""
    if isinstance(value, BaseException):
        return [
            str(value),
            repr(value),
            str(getattr(value, "message", "")),
            str(getattr(value, "help", "")),
            "".join(traceback.format_exception(value)),
        ]
    if isinstance(value, m.Step):
        shown = [repr(value), str(value)]
        for request in value.requests:
            shown += [repr(request), str(request), request.url, repr(request.headers)]
            shown += [str(vars_of(header)) for header in request.headers]
        if value.result is not None:
            shown += texts(value.result)
        return shown
    if isinstance(value, m.CompileResult):
        return [repr(value), str(value), value.to_json(), str(value.to_dict()), str(value.warnings)]
    return [repr(value), str(value)]


def vars_of(header: m.RequestHeader) -> dict[str, str | None]:
    """The fields of a header."""
    return {
        "name": header.name,
        "value": header.value,
        "secret": header.secret,
        "prefix": header.prefix,
    }


# ---------------------------------------------------------------------------
# compile_step and the request classes
# ---------------------------------------------------------------------------


def test_need_step_gives_the_need_form_of_the_core_and_its_repr_shows_the_template_form() -> None:
    source = CORE["inputs"]["need"]["source"]
    allow = CORE["inputs"]["need"]["allow"]
    network = step_net(allow, secrets={"TOKEN": {"value": PLANTED, "origin": allow[0]}})
    need = outcome(lambda: m.compile_step(source, network=network))
    shown = texts(need)
    # The secret value and the run key are absent, checked first, with fixed messages.
    found_secret = sum(PLANTED in text for text in shown)
    found_key = sum(RUN_KEY in text for text in shown)
    assert found_secret == 0, "a text of the need step holds no secret value"
    assert found_key == 0, "a text of the need step holds no run key"
    # Control: the scan finds the planted values in the option that the test gave.
    control = [PLANTED in repr(network), RUN_KEY in repr(network)]
    assert control == [True, True], "control: the option holds the planted values"

    assert isinstance(need, m.Step)
    core = CORE["outputs"]["need"]
    assert need.kind == "need"
    assert need.result is None
    assert need.body_bytes_left == core["bodyBytesLeft"]
    assert [request_form(request) for request in need.requests] == core["requests"]

    # repr and str give the template form only: no expanded path and no header.
    request = need.requests[0]
    assert repr(request) == (
        f'Request(id="{core["requests"][0]["id"]}", method="GET", '
        'template="https://a.example/items/{{id}}", origin="https://a.example")'
    )
    assert str(request) == repr(request)
    assert "/items/7" in request.url, "control: the expanded path is in the URL"
    for text in (repr(need), repr(request)):
        assert "/items/7" not in text
        assert "Authorization" not in text
        assert "kept" not in text
    # A header repr shows its name, and the secret name and prefix of a secret header.
    secret_header, text_header = request.headers
    assert repr(secret_header) == 'RequestHeader(name="Authorization", secret="TOKEN", prefix="Bearer ")'
    assert repr(text_header) == 'RequestHeader(name="X-Plain")'
    assert text_header.value == "kept", "control: the getter gives the header value"
    assert repr(need) == f"Step(kind=\"need\", requests=[{request!r}], body_bytes_left={core['bodyBytesLeft']})"


def test_the_step_classes_are_frozen_and_python_can_not_make_a_request() -> None:
    need = m.compile_step(entry("https://a.example/a"), network=step_net(["a.example"]))
    request = need.requests[0]
    with pytest.raises(AttributeError):
        need.kind = "done"  # type: ignore[misc]
    with pytest.raises(AttributeError):
        request.url = "https://b.example/"  # type: ignore[misc]
    with pytest.raises(AttributeError):
        request.bogus = 1  # type: ignore[attr-defined]
    with pytest.raises(AttributeError):
        request.body = b"x"  # type: ignore[misc]
    for cls in (m.Step, m.Request, m.RequestHeader):
        with pytest.raises(TypeError):
            cls()
    # Control: the getters give the sender fields. A GET request has no body.
    assert request.url == "https://a.example/a"
    assert request.headers == []
    assert request.method == "GET"
    assert request.body is None


def test_tp75_python_row_each_shared_vector_gives_its_request_bytes_or_its_code() -> None:
    variable = VECTORS["variable"]
    vectors = VECTORS["vectors"]
    assert len(vectors) == 12
    assert vectors[0]["name"] == "abc"
    # Control: the first vector gives bytes in each placement.
    assert all("code" not in vectors[0][placement] for placement in ("path", "query", "header"))
    for vector in vectors:
        value = "".join(chr(int(point[2:], 16)) for point in vector["codepoints"])
        for placement in ("path", "query", "header"):
            expected = vector[placement]
            label = f"{vector['name']} {placement}"
            try:
                step = m.compile_step(
                    VECTORS["sources"][placement],
                    vars={variable: value},
                    network=step_net(VECTORS["allow"]),
                )
            except m.MdsError as err:
                assert err.code == expected.get("code"), label
                continue
            assert "code" not in expected, f"{label}: expected the code"
            assert step.kind == "need", label
            assert len(step.requests) == 1, label
            request = step.requests[0]
            if placement == "header":
                assert request.headers[0].name == "X-V", label
                assert request.headers[0].value == expected["value"], label
            else:
                assert request.url == expected["url"], label


def test_tp75_python_body_row_each_shared_vector_with_a_body_row_gives_its_body_bytes() -> None:
    variable = VECTORS["variable"]
    rows = [vector for vector in VECTORS["vectors"] if "body" in vector]
    # Control: the rows hold the vector abc, and a vector with no body row is not compiled.
    assert len(rows) == 5
    assert rows[0]["name"] == "abc"
    network = step_net(VECTORS["allow"], allow_methods=VECTORS["methods"])
    for vector in rows:
        value = "".join(chr(int(point[2:], 16)) for point in vector["codepoints"])
        step = m.compile_step(VECTORS["sources"]["body"], vars={variable: value}, network=network)
        assert step.kind == "need", vector["name"]
        assert len(step.requests) == 1, vector["name"]
        request = step.requests[0]
        assert request.method == "POST", vector["name"]
        assert request.body == vector["body"]["text"].encode("utf-8"), vector["name"]


def test_tp131_python_part_the_method_grant_list_rules_and_no_repeated_build_key() -> None:
    source = post_entry("https://a.example/a")
    vars_ = {"v": "abc"}
    # Control: POST alone parses. No call of this test sends a request.
    need = m.compile_step(source, vars=vars_, network=step_net(["a.example"], allow_methods=["POST"]))
    assert [request.method for request in need.requests] == ["POST"]
    grammar = "expected POST, PUT, PATCH, DELETE or OPTIONS"
    cases: list[tuple[object, str]] = [
        (
            ["POST", "PUT", "PATCH", "DELETE", "OPTIONS", "POST"],
            "network.allow_methods: a method grant has at most 5 methods",
        ),
        (["POST", "GET"], "network.allow_methods: GET and HEAD need no method grant"),
        (["PUT", "PUT"], "network.allow_methods: a method grant names a method twice"),
        (["POST", "TRACE"], f"network.allow_methods[1]: {grammar}"),
        (["post"], f"network.allow_methods[0]: {grammar}"),
        ("POST", "network.allow_methods must be an array, got string"),
    ]
    for methods, text in cases:
        message = f"invalid options: {text}"
        driver = {"allow": ["a.example"], "allow_methods": methods}
        assert_options_error(lambda: m.compile(source, vars=vars_, network=driver), message)
        assert_options_error(
            lambda: m.compile_step(source, vars=vars_, network={**driver, "run_key": RUN_KEY}),
            message,
        )
    # Python has no repeated build: the mark and its separate grant are unknown keys in
    # each spelling.
    for key in ("repeated_build", "allow_repeated_methods", "repeatedBuild", "allowRepeatedMethods"):
        driver = {"allow": ["a.example"], "allow_methods": ["POST"], key: True}
        assert_options_error(
            lambda: m.compile(source, vars=vars_, network=driver),
            f'invalid options: network: unknown option key "{key}"; recognised keys are: {DRIVER_KEYS}',
        )
        assert_options_error(
            lambda: m.compile_step(source, vars=vars_, network={**driver, "run_key": RUN_KEY}),
            f'invalid options: network: unknown option key "{key}"; recognised keys are: {STEP_KEYS}',
        )


def test_tp78_python_part_a_state_key_that_is_not_a_request_id_fails() -> None:
    network = step_net(["a.example", "b.example"])
    need = m.compile_step(TWO, network=network)
    assert len(need.requests) == 2
    # Control: the exact hex keys complete.
    done = m.compile_step(TWO, network=network, state=answer_each(need, ok('{"n": 1}')))
    assert done.kind == "done"
    assert done.requests == []
    assert done.body_bytes_left is None
    assert done.result is not None and done.result.output == "11\n"

    assert_options_error(
        lambda: m.compile_step(TWO, network=network, state={"responses": {"a": ok('{"n": 1}')}}),
        "invalid options: the fetch state holds a key that is not a request ID",
    )


def test_tp90_python_part_a_state_with_an_unknown_field_or_failure_kind_fails() -> None:
    network = step_net(["a.example", "b.example"])
    need = m.compile_step(TWO, network=network)
    state = answer_each(need, ok('{"n": 1}'))
    # Control: an identical resume completes with the same result.
    first = m.compile_step(TWO, network=network, state=state)
    second = m.compile_step(TWO, network=network, state=state)
    assert first.result is not None and second.result is not None
    assert first.result == second.result
    assert first.result.output == "11\n"

    request_id = need.requests[0].id

    def with_response(response: dict[str, Any]) -> dict[str, Any]:
        return {"responses": {**state["responses"], request_id: response}}

    cases = [
        (
            {**state, "options": {"allow": ["c.example"]}},
            'invalid options: the fetch state: unknown option key "options"; '
            "recognised keys are: responses",
        ),
        (
            with_response({**ok('{"n": 1}'), "cookies": []}),
            'invalid options: a fetch state response: unknown option key "cookies"; '
            "recognised keys are: status, headers, body",
        ),
        (
            with_response({"failed": "refused"}),
            "invalid options: a fetch state response failure must be one of: timeout, "
            "connect, tls, address-refused, origin-refused, method-refused, body-too-large, "
            "headers-too-large, protocol",
        ),
    ]
    for bad, message in cases:
        assert_options_error(lambda: m.compile_step(TWO, network=network, state=bad), message)
    assert_options_error(
        lambda: m.compile_step(TWO, network=network, state="{}"),  # type: ignore[arg-type]
        "invalid options: the fetch state must be an object, got string",
    )
    assert_options_error(
        lambda: m.compile_step(TWO, network=network, state={"responses": {request_id: object()}}),
        "invalid state: a value is not a JSON value",
    )


def test_ac38_each_failure_kind_of_a_planted_state_gives_the_error_of_the_core() -> None:
    source = CORE["inputs"]["refusal"]["source"]
    network = step_net(CORE["inputs"]["refusal"]["allow"])
    need = m.compile_step(source, network=network)
    assert len(need.requests) == 1
    request_id = need.requests[0].id
    kinds = list(CORE["outputs"]["refusals"])
    assert len(kinds) == 9
    for kind in kinds:
        err = raised(
            lambda: m.compile_step(
                source, network=network, state={"responses": {request_id: {"failed": kind}}}
            )
        )
        assert error_form(err) == CORE["outputs"]["refusals"][kind], kind
    # Control: a 200 answer to the same request completes.
    done = m.compile_step(source, network=network, state={"responses": {request_id: ok('{"n": 1}')}})
    assert done.result is not None and done.result.output == "1\n"


def test_ac38_an_origin_that_is_not_in_the_allow_list_gives_the_error_of_the_core() -> None:
    source = CORE["inputs"]["denied"]["source"]
    err = raised(lambda: m.compile_step(source, network=step_net(CORE["inputs"]["denied"]["allow"])))
    assert error_form(err) == CORE["outputs"]["denied"]
    # Control: the same source with its origin in the allow list needs its request.
    granted = m.compile_step(source, network=step_net(CORE["inputs"]["refusal"]["allow"]))
    assert granted.kind == "need"


def test_tp84_python_part_with_no_network_option_no_function_asks_for_a_request() -> None:
    source = entry("https://a.example/a")
    assert raised(lambda: m.compile(source)).code == "mds::network_denied"
    with pytest.raises(TypeError, match="network"):
        m.compile_step(source)  # type: ignore[call-arg]
    assert_options_error(
        lambda: m.compile_step(source, network=None),  # type: ignore[arg-type]
        "invalid options: network must be an object, got null",
    )
    assert_options_error(
        lambda: m.compile_step(source, network={"allow": ["a.example"]}),
        'invalid options: network needs the key "run_key"',
    )
    # Control: with the option, the step needs the one request.
    assert len(m.compile_step(source, network=step_net(["a.example"])).requests) == 1


def test_compile_step_resolves_an_import_against_base_path(tmp_path: pathlib.Path) -> None:
    root = project(
        tmp_path,
        {
            "main.mds": '@import "./lib.mds" as lib\n@include lib\n',
            "lib.mds": entry("https://a.example/lib"),
        },
    )
    source = (root / "main.mds").read_bytes().decode()
    err = raised(lambda: m.compile_step(source, base_path=root, network=step_net(["a.example"])))
    assert err.code == "mds::network_denied"
    assert err.message.endswith(
        "import-opt-in: a network entry of an imported module needs the import opt-in"
    )
    # Control: with the import opt-in, the step needs the request of the imported entry.
    network = step_net(["a.example"], allow_imports=True)
    need = m.compile_step(source, base_path=root, network=network)
    assert [request.url for request in need.requests] == ["https://a.example/lib"]
    done = m.compile_step(source, base_path=root, network=network, state=answer_each(need, ok('{"n": 4}')))
    assert done.result is not None and done.result.output == "4\n"


def test_the_run_key_is_absent_from_the_message_of_a_bad_run_key_and_of_a_refused_option() -> None:
    wrong = RUN_KEY[:63] + "G"
    source = entry("https://a.example/a")
    errors = [
        outcome(lambda: m.compile_step(source, network={"allow": ["a.example"], "run_key": wrong})),
        outcome(lambda: m.compile(source, network=step_net(["a.example"]))),
        outcome(lambda: m.compile_step(source, network={"allow": [7], "run_key": RUN_KEY})),
    ]
    shown = [text for err in errors for text in texts(err)]
    found_key = sum(RUN_KEY in text for text in shown)
    found_part = sum(RUN_KEY[:63] in text for text in shown)
    assert found_key == 0, "an error text holds no run key"
    assert found_part == 0, "an error text holds no part of a run key"
    # Control: the check finds the key in a text that holds it.
    assert sum(RUN_KEY in text for text in [f"x {RUN_KEY} y"]) == 1, "control: the check finds the key"
    # Each error is the option error of the binding.
    for err in errors:
        assert isinstance(err, m.MdsError)
        assert err.code == "mds::invalid_options"
    assert errors[1].message == (  # type: ignore[union-attr]
        f'invalid options: network: unknown option key "run_key"; recognised keys are: {DRIVER_KEYS}'
    )


# ---------------------------------------------------------------------------
# The network keyword of the compile functions: listeners on 127.0.0.1:0
# ---------------------------------------------------------------------------

# One accept wait of a listener, and the most waits: 60 s at most.
POLL_SECONDS = 0.05
MAX_POLLS = 1200
# The bounds of one read of a request head.
READ_SECONDS = 5.0
MAX_READS = 16
# The bound of a join of a listener thread, and of a held connection.
JOIN_SECONDS = 5.0
HOLD_SECONDS = 20.0
# The hold of a slow listener. A timed wait on Windows can end up to one timer tick
# (1/64 s) early, so a check of a hold allows one tick.
SLOW_SECONDS = 0.3
TIMER_TICK_SECONDS = 1 / 64

Handler = Callable[["Listener", socket.socket], None]


class Listener:
    """A TCP listener on 127.0.0.1:0 in a thread of this process.

    ``handle(listener, conn)`` serves each connection on its own thread. The listener
    counts its connections and keeps the bytes that each handler gives to ``keep``.
    ``close`` stops every thread of the listener, each join with a fixed bound.
    """

    def __init__(self, handle: Handler) -> None:
        self._server = socket.create_server(("127.0.0.1", 0))
        self._server.settimeout(POLL_SECONDS)
        self.port: int = self._server.getsockname()[1]
        self.origin = f"http://127.0.0.1:{self.port}"
        self.stop = threading.Event()
        self._handle = handle
        self._lock = threading.Lock()
        self._connections = 0
        self._received: list[bytes] = []
        self._sockets: list[socket.socket] = []
        self._threads: list[threading.Thread] = []
        self._start(self._accept)

    def _start(self, target: Callable[..., None], *args: object) -> None:
        thread = threading.Thread(target=target, args=args, daemon=True)
        with self._lock:
            self._threads.append(thread)
        thread.start()

    def _accept(self) -> None:
        for _ in range(MAX_POLLS):
            if self.stop.is_set():
                return
            try:
                conn, _ = self._server.accept()
            except TimeoutError:
                continue
            except OSError:
                return
            conn.settimeout(READ_SECONDS)
            with self._lock:
                self._connections += 1
                self._sockets.append(conn)
            self._start(self._serve, conn)

    def _serve(self, conn: socket.socket) -> None:
        try:
            self._handle(self, conn)
        except OSError:
            pass
        finally:
            conn.close()

    def keep(self, data: bytes) -> None:
        with self._lock:
            self._received.append(data)

    def connections(self) -> int:
        with self._lock:
            return self._connections

    def received(self) -> bytes:
        with self._lock:
            return b"".join(self._received)

    def paths(self) -> list[str]:
        """The path of each HTTP request that the listener kept, in arrival order."""
        with self._lock:
            heads = list(self._received)
        return [head.split(b" ", 2)[1].decode() for head in heads if head.count(b" ") >= 2]

    def close(self) -> None:
        self.stop.set()
        with self._lock:
            sockets = list(self._sockets)
            threads = list(self._threads)
        for conn in sockets:
            try:
                conn.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
        self._server.close()
        for thread in threads:
            thread.join(JOIN_SECONDS)


def read_head(conn: socket.socket) -> bytes:
    """The head of one HTTP request: the bytes up to the first empty line."""
    data = b""
    for _ in range(MAX_READS):
        if b"\r\n\r\n" in data:
            break
        chunk = conn.recv(4096)
        if not chunk:
            break
        data += chunk
    return data


def http_answer(conn: socket.socket, body: str) -> None:
    data = body.encode()
    head = f"HTTP/1.1 200 OK\r\nContent-Length: {len(data)}\r\nConnection: close\r\n\r\n"
    conn.sendall(head.encode() + data)


def answer(body: str = '{"n": 1}', delay: float = 0.0) -> Handler:
    """Answer each request with HTTP 200 and ``body``, after ``delay`` seconds."""

    def handle(listener: Listener, conn: socket.socket) -> None:
        listener.keep(read_head(conn))
        if delay and listener.stop.wait(delay):
            return
        http_answer(conn, body)

    return handle


def route(bodies: dict[str, str]) -> Handler:
    """Answer the request of each path with its body, and each other path with ``{}``."""

    def handle(listener: Listener, conn: socket.socket) -> None:
        head = read_head(conn)
        listener.keep(head)
        path = head.split(b" ", 2)[1].decode() if head.count(b" ") >= 2 else ""
        http_answer(conn, bodies.get(path, "{}"))

    return handle


def not_found(listener: Listener, conn: socket.socket) -> None:
    """Keep the request head and answer HTTP 404 with no body."""
    listener.keep(read_head(conn))
    conn.sendall(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")


def silent(listener: Listener, conn: socket.socket) -> None:
    """Read the request and never answer, until the listener stops."""
    listener.keep(read_head(conn))
    listener.stop.wait(HOLD_SECONDS)


def not_tls(listener: Listener, conn: socket.socket) -> None:
    """Keep the first bytes of the connection and answer them with plain text."""
    listener.keep(conn.recv(4096))
    conn.sendall(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")


def read_request(conn: socket.socket) -> bytes:
    """The head and the body of one HTTP request. The body is ``Content-Length`` bytes,
    read in at most ``MAX_READS`` reads."""
    data = read_head(conn)
    head, _, body = data.partition(b"\r\n\r\n")
    length = 0
    for line in head.split(b"\r\n")[1:]:
        name, _, value = line.partition(b":")
        if name.strip().lower() == b"content-length":
            length = int(value.strip())
    for _ in range(MAX_READS):
        if len(body) >= length:
            break
        chunk = conn.recv(4096)
        if not chunk:
            break
        body += chunk
    return head + b"\r\n\r\n" + body


def answer_body(listener: Listener, conn: socket.socket) -> None:
    """Keep the head and the body of the request and answer HTTP 200 with ``{"n": 1}``."""
    listener.keep(read_request(conn))
    http_answer(conn, '{"n": 1}')


def test_tp84_python_part_with_no_network_option_no_compile_connects(tmp_path: pathlib.Path) -> None:
    server = Listener(answer())
    try:
        source = entry(f"{server.origin}/a")
        root = project(tmp_path, {"main.mds": source})
        modules = {"main.mds": source}
        assert raised(lambda: m.compile(source)).code == "mds::network_denied"
        assert raised(lambda: m.compile_file(root / "main.mds")).code == "mds::network_denied"
        assert raised(lambda: m.compile_virtual(modules, "main.mds")).code == "mds::network_denied"
        assert raised(lambda: m.compile(source, network=None)).code == "mds::network_denied"
        assert server.connections() == 0, "no compile with no network option connects"
        # Control: with the option, each compile function connects exactly once.
        network = {"allow": [server.origin]}
        assert m.compile(source, network=network).output == "1\n"
        assert server.connections() == 1
        assert m.compile_file(root / "main.mds", network=network).output == "1\n"
        assert server.connections() == 2
        assert m.compile_virtual(modules, "main.mds", network=network).output == "1\n"
        assert server.connections() == 3
    finally:
        server.close()


def test_tp94_python_part_another_python_thread_runs_while_the_compile_waits() -> None:
    server = Listener(answer(delay=SLOW_SECONDS))
    ticks = [0]
    stop = threading.Event()

    def count() -> None:
        for _ in range(MAX_POLLS):
            if stop.wait(0.01):
                return
            ticks[0] += 1

    counter = threading.Thread(target=count, daemon=True)
    try:
        counter.start()
        source = entry(f"{server.origin}/a")
        before = ticks[0]
        started = time.perf_counter()
        result = m.compile(source, network={"allow": [server.origin]})
        waited = time.perf_counter() - started
        during = ticks[0] - before
    finally:
        stop.set()
        counter.join(JOIN_SECONDS)
        server.close()
    assert result.output == "1\n"
    # Control: the compile waited for the slow listener, so the count covers the wait.
    assert waited >= SLOW_SECONDS - TIMER_TICK_SECONDS, "the compile waits for the slow listener"
    assert during >= 3, "the counter thread runs while the compile waits"
    assert server.connections() == 1


def test_tp94_control_the_same_compile_with_a_listener_that_answers_at_once_ends() -> None:
    server = Listener(answer())
    try:
        result = m.compile(entry(f"{server.origin}/a"), network={"allow": [server.origin]})
    finally:
        server.close()
    assert result.output == "1\n"
    assert server.connections() == 1


def test_tp99_python_part_a_narrower_grant_refuses_and_an_unknown_network_key_fails(
    tmp_path: pathlib.Path,
) -> None:
    server = Listener(answer())
    try:
        source = entry(f"{server.origin}/a")
        root = project(tmp_path, {"main.mds": source})
        narrow = {"allow": ["http://127.0.0.1:1"]}
        for call in (
            lambda: m.compile(source, network=narrow),
            lambda: m.compile_file(root / "main.mds", network=narrow),
            lambda: m.compile_virtual({"main.mds": source}, "main.mds", network=narrow),
            lambda: m.compile_step(source, network=step_net(narrow["allow"])),
        ):
            err = raised(call)
            assert err.code == "mds::network_denied"
            assert err.message.endswith("allow-list: the origin is not in the allow list")
        typo = {"allow": [server.origin], "allowImports": True}
        driver_message = (
            'invalid options: network: unknown option key "allowImports"; '
            f"recognised keys are: {DRIVER_KEYS}"
        )
        assert_options_error(lambda: m.compile(source, network=typo), driver_message)
        assert_options_error(lambda: m.compile_file(root / "main.mds", network=typo), driver_message)
        assert_options_error(
            lambda: m.compile_virtual({"main.mds": source}, "main.mds", network=typo), driver_message
        )
        assert_options_error(
            lambda: m.compile_step(source, network={**typo, "run_key": RUN_KEY}),
            'invalid options: network: unknown option key "allowImports"; '
            f"recognised keys are: {STEP_KEYS}",
        )
        assert server.connections() == 0
        # Control: the wider grant sends once.
        assert m.compile(source, network={"allow": [server.origin]}).output == "1\n"
        assert server.connections() == 1
    finally:
        server.close()


def test_ac42_compile_file_refuses_a_bad_network_option_before_it_reads_the_file(
    tmp_path: pathlib.Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.chdir(tmp_path)
    missing = pathlib.Path("absent.mds")
    assert_options_error(
        lambda: m.compile_file(missing, network={"allow": ["a.example"], "allow_imports": "yes"}),
        "invalid options: network.allow_imports must be a boolean, got string",
    )
    # Control: a valid option reaches the missing entry.
    err = raised(lambda: m.compile_file(missing, network={"allow": ["a.example"]}))
    assert err.code == "mds::file_not_found"
    assert err.message == "file not found: absent.mds"


def test_tp116_python_part_start_and_resume_give_equal_requests_and_the_driver_output() -> None:
    server = Listener(route({"/user": '{"id": "u1"}', "/users/u1/repos": '{"count": 3}'}))
    try:
        source = (
            "---\ndata:\n"
            f'  user:\n    url: "{server.origin}/user"\n'
            f'  repos:\n    url: "{server.origin}/users/{{{{user.id}}}}/repos"\n'
            "---\n{{repos.count}}\n"
        )
        driven = m.compile(source, network={"allow": [server.origin]})
    finally:
        server.close()
    assert server.connections() == 2
    assert server.paths() == ["/user", "/users/u1/repos"]

    network = step_net([server.origin])
    first = m.compile_step(source, network=network)
    assert [request_form(r) for r in first.requests] == [
        request_form(r) for r in m.compile_step(source, network=network).requests
    ]
    assert [r.url for r in first.requests] == [f"{server.origin}/user"]
    state = answer_each(first, ok('{"id": "u1"}'))
    second = m.compile_step(source, network=network, state=state)
    assert [request_form(r) for r in second.requests] == [
        request_form(r) for r in m.compile_step(source, network=network, state=state).requests
    ]
    assert [r.url for r in second.requests] == [f"{server.origin}/users/u1/repos"]
    state = {"responses": {**state["responses"], **answer_each(second, ok('{"count": 3}'))["responses"]}}
    done = m.compile_step(source, network=network, state=state)
    assert done.kind == "done"
    # The start and resume path gives the result of the driver, field for field.
    assert done.result == driven
    assert driven.output == "3\n"


def test_tp96_python_part_a_response_value_in_a_next_url_that_gets_404_is_absent_from_the_error() -> None:
    marker = "marker-from-response-405"
    first = Listener(answer(f'{{"x": "{marker}"}}'))
    second = Listener(not_found)
    try:
        template = f"{second.origin}/b/{{{{a.x}}}}"
        source = (
            f'---\ndata:\n  a:\n    url: "{first.origin}/a"\n'
            f'  b:\n    url: "{template}"\n---\n{{{{b.n}}}}\n'
        )
        err = raised(lambda: m.compile(source, network={"allow": [first.origin, second.origin]}))
    finally:
        first.close()
        second.close()
    # The response value is absent from the message, the help, str and each other text of
    # the error, checked first, with a fixed message.
    found = sum(marker in text for text in texts(err))
    assert found == 0, "an error shows no response value"
    assert err.code == "mds::network"
    assert f'URL "{template}"' in err.message, "the error names the URL template"
    assert err.message.endswith("the server answered with HTTP status 404"), "the error names the status"
    # Control: the second listener got the value in its path.
    assert second.paths() == [f"/b/{marker}"]
    assert first.paths() == ["/a"]


def test_tp119_python_part_an_unlisted_host_and_a_silent_listener_give_the_core_errors() -> None:
    server = Listener(silent)
    try:
        source = entry(f"{server.origin}/a")
        unlisted = {"allow": [f"http://127.0.0.1:{server.port + 1}"]}
        denied = raised(lambda: m.compile(source, network=unlisted))
        assert error_form(denied) == with_port(CORE["outputs"]["denied"], server.port)
        assert server.connections() == 0
        # The sender waits for the request timeout of the core.
        err = raised(lambda: m.compile(source, network={"allow": [server.origin]}))
    finally:
        server.close()
    assert server.connections() == 1
    # The answer is the fixed failure kind: no text of the platform is in the message.
    assert error_form(err) == refusal("timeout", server.port)


def test_tp121_python_part_an_http_entry_of_an_imported_module_needs_allow_imports(
    tmp_path: pathlib.Path,
) -> None:
    server = Listener(answer())
    try:
        root = project(
            tmp_path,
            {
                "main.mds": '@import "./lib.mds" as lib\n@include lib\n',
                "lib.mds": entry(f"{server.origin}/lib"),
            },
        )
        main = root / "main.mds"
        for network in ({"allow": [server.origin]}, {"allow": [server.origin], "allow_imports": False}):
            err = raised(lambda: m.compile_file(main, network=network))
            assert err.code == "mds::network_denied"
            assert err.message.endswith(
                "import-opt-in: a network entry of an imported module needs the import opt-in"
            )
        assert server.connections() == 0
        # Control: with allow_imports, one connection.
        result = m.compile_file(main, network={"allow": [server.origin], "allow_imports": True})
        assert result.output == "1\n"
        assert server.connections() == 1
        assert server.paths() == ["/lib"]
    finally:
        server.close()


def test_tp89_python_part_no_request_result_or_error_shows_a_secret_value_or_the_run_key() -> None:
    plain = Listener(answer())
    tls = Listener(not_tls)
    try:
        # A secret origin must use https, and the binding takes no extra trust root, so the
        # request of the secret goes to a listener that answers the handshake with text.
        secret_origin = f"https://127.0.0.1:{tls.port}"
        allow = [plain.origin, secret_origin]
        secrets = {"TOKEN": {"value": PLANTED, "origin": secret_origin}}
        network = {"allow": allow, "secrets": secrets}
        stepped = {**network, "run_key": RUN_KEY}
        secret_source = (
            f'---\ndata:\n  a:\n    url: "{secret_origin}/items/{{{{id}}}}"\n    headers:\n'
            "      Authorization: {secret: TOKEN, prefix: 'Bearer '}\n---\n{{a.n}}\n"
        )
        plain_source = entry(f"{plain.origin}/a")
        id_vars = {"id": "7"}

        failed = outcome(lambda: m.compile(secret_source, vars=id_vars, network=network))
        need = outcome(lambda: m.compile_step(secret_source, vars=id_vars, network=stepped))
        failed_step = outcome(
            lambda: m.compile_step(
                secret_source,
                vars=id_vars,
                network=stepped,
                state=answer_each(need, {"failed": "tls"}),  # type: ignore[arg-type]
            )
        )
        done = outcome(lambda: m.compile(plain_source, network=network))
        denied = outcome(
            lambda: m.compile_step(plain_source, network={**stepped, "allow": [secret_origin]})
        )
        refused = outcome(lambda: m.compile(plain_source, network=stepped))
        bad_value = outcome(
            lambda: m.compile(
                plain_source,
                network={**network, "secrets": {"TOKEN": {"value": PLANTED + "\r\n", "origin": secret_origin}}},
            )
        )
        not_json = outcome(
            lambda: m.compile(
                plain_source,
                network={**network, "secrets": {"TOKEN": {"value": PLANTED, "origin": object()}}},
            )
        )
        outcomes = [failed, need, failed_step, done, denied, refused, bad_value, not_json]
        shown = [text for value in outcomes for text in texts(value)]
        shown.append(tls.received().decode("latin-1"))
        # The secret value and the run key are absent, checked first, with fixed messages.
        found_secret = sum(PLANTED in text for text in shown)
        found_key = sum(RUN_KEY in text for text in shown)
        assert found_secret == 0, "a sink holds no secret value"
        assert found_key == 0, "a sink holds no run key"
    finally:
        plain.close()
        tls.close()
    # Controls: the scan finds the planted values where they are, the need step holds the
    # secret header, and each call reached its listener.
    control = [PLANTED in repr(stepped), RUN_KEY in repr(stepped)]
    assert control == [True, True], "control: the scan finds a planted value"
    assert isinstance(need, m.Step)
    assert [vars_of(header) for header in need.requests[0].headers] == [
        {"name": "Authorization", "value": None, "secret": "TOKEN", "prefix": "Bearer "}
    ]
    assert isinstance(failed, m.MdsError)
    assert failed.code == "mds::network"
    assert failed.message.endswith("the TLS handshake failed")
    assert tls.connections() == 1
    assert len(tls.received()) > 0, "the listener gets the handshake"
    assert isinstance(failed_step, m.MdsError)
    assert error_form(failed_step) == error_form(failed)
    assert isinstance(done, m.CompileResult)
    assert done.output == "1\n"
    assert plain.connections() == 1
    assert isinstance(denied, m.MdsError)
    assert denied.code == "mds::network_denied"
    for err in (refused, bad_value, not_json):
        assert isinstance(err, m.MdsError)
        assert err.code == "mds::invalid_options"
    assert not_json.message == "invalid network: a value is not a JSON value"  # type: ignore[union-attr]


# ---------------------------------------------------------------------------
# Effect methods and request bodies
# ---------------------------------------------------------------------------


def test_tp101_python_part_a_post_entry_needs_allow_methods_and_with_it_one_post_sends_the_body() -> None:
    server = Listener(answer_body)
    try:
        source = post_entry(f"{server.origin}/a")
        vars_ = {"v": "abc"}
        err = raised(lambda: m.compile(source, vars=vars_, network={"allow": [server.origin]}))
        assert err.code == "mds::network_denied"
        assert err.message.endswith("method: the method is not in the method grant of the host")
        assert server.connections() == 0, "a refused method opens no connection"
        # Control: with the method grant, the compile sends one POST with the body bytes.
        network = {"allow": [server.origin], "allow_methods": ["POST"]}
        result = m.compile(source, vars=vars_, network=network)
    finally:
        server.close()
    assert result.output == "1\n"
    assert server.connections() == 1
    head, _, body = server.received().partition(b"\r\n\r\n")
    assert head.startswith(b"POST /a HTTP/1.1\r\n")
    assert b"\r\ncontent-type: application/json\r\n" in head.lower() + b"\r\n"
    assert body == b'{"v":"abc"}'


def test_tp105_python_part_a_delete_entry_in_an_imported_module_is_refused(
    tmp_path: pathlib.Path,
) -> None:
    server = Listener(answer_body)
    try:
        root = project(
            tmp_path,
            {
                "main.mds": '@import "./lib.mds" as lib\n@include lib\n',
                "lib.mds": delete_entry(f"{server.origin}/lib"),
                "entry.mds": delete_entry(f"{server.origin}/entry"),
            },
        )
        network = {"allow": [server.origin], "allow_imports": True, "allow_methods": ["DELETE"]}
        err = raised(lambda: m.compile_file(root / "main.mds", network=network))
        assert err.code == "mds::network_denied"
        assert err.message.endswith("method: an effect method is allowed in the entry module only")
        assert server.connections() == 0, "an imported effect method opens no connection"
        # Control: the same entry in the entry module sends one DELETE.
        result = m.compile_file(root / "entry.mds", network=network)
    finally:
        server.close()
    assert result.output == "1\n"
    assert server.connections() == 1
    assert server.received().startswith(b"DELETE /entry HTTP/1.1\r\n")


def test_tp142_python_part_the_body_marker_is_absent_from_each_repr_and_error_and_the_body_holds_it() -> None:
    server = Listener(answer_body)
    try:
        source = post_entry(f"{server.origin}/a")
        vars_ = {"v": BODY_MARKER}
        granted = {"allow": [server.origin], "allow_methods": ["POST"]}
        need = outcome(lambda: m.compile_step(source, vars=vars_, network={**granted, "run_key": RUN_KEY}))
        ungranted = outcome(lambda: m.compile(source, vars=vars_, network={"allow": [server.origin]}))
        failed = outcome(
            lambda: m.compile_step(
                source,
                vars=vars_,
                network={**granted, "run_key": RUN_KEY},
                state=answer_each(need, {"failed": "method-refused"}),  # type: ignore[arg-type]
            )
        )
        sent = outcome(lambda: m.compile(source, vars=vars_, network=granted))
        shown = [text for value in (need, ungranted, failed, sent) for text in texts(value)]
        # The body marker is absent, checked first, with a fixed message.
        found = sum(BODY_MARKER in text for text in shown)
        assert found == 0, "a text of a step, a result or an error holds no body marker"
    finally:
        server.close()
    assert isinstance(need, m.Step)
    request = need.requests[0]
    assert repr(request) == (
        f'Request(id="{request.id}", method="POST", '
        f'template="{server.origin}/a", origin="{server.origin}")'
    )
    assert isinstance(ungranted, m.MdsError)
    assert ungranted.code == "mds::network_denied"
    assert isinstance(failed, m.MdsError)
    assert error_form(failed) == refusal("method-refused", server.port)
    assert isinstance(sent, m.CompileResult)
    assert sent.output == "1\n"
    assert server.connections() == 1
    # Controls: the body getter and the listener hold the marker.
    marker = BODY_MARKER.encode()
    control = [request.body == b'{"v":"' + marker + b'"}', marker in server.received()]
    assert control == [True, True], "control: the body getter and the listener hold the marker"
