"""Pytest plugin for the qutebrowser pilot. Preserve exact parameterized node IDs."""

import json
import os
from pathlib import Path

labels = set(json.loads(Path(os.environ["REPAIR_LABELS"]).read_text()))
outcomes = {}
errors = []


def pytest_addoption(parser):
    # Expose qutebrowser's headless error reporting switch to the test process.
    parser.addoption("--no-err-windows", action="store_true")


def pytest_configure(config):
    # Offscreen Qt sometimes probes Linux network interfaces between tests.
    # Only ignore this exact host diagnostic. Keep project warnings intact.
    config.addinivalue_line(
        "qt_log_ignore",
        r"^Could not create AF_NETLINK socket \(Operation not permitted\)$",
    )


def pytest_collection_modifyitems(config, items):
    other = [item for item in items if item.nodeid not in labels]
    config.hook.pytest_deselected(items=other)
    items[:] = [item for item in items if item.nodeid in labels]


def pytest_collectreport(report):
    if report.failed:
        errors.append(report.nodeid)


def pytest_runtest_logreport(report):
    if report.failed or report.skipped or report.when == "call":
        expected = report.skipped and hasattr(report, "wasxfail")
        outcomes[report.nodeid] = "xfail" if expected else report.outcome


def pytest_sessionfinish(session, exitstatus):
    Path(os.environ["REPAIR_RESULTS"]).write_text(
        json.dumps({"outcomes": outcomes, "errors": errors})
    )
