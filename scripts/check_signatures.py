# /// script
# dependencies = ["pyhanko[opentype]>=0.29", "pyhanko-certvalidator"]
# ///
"""Signs the fixtures with simulated tokens and checks the files with pyHanko.

pyHanko is a separate implementation, so it finds errors that the app cannot see
in its own output. Build the app and run setup-test-tokens.sh first, then run:
    uv run scripts/check_signatures.py
"""
import os
import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from pyhanko.keys import load_cert_from_pemder
from pyhanko.pdf_utils.reader import PdfFileReader
from pyhanko.sign.validation import validate_pdf_signature
from pyhanko.sign.validation.dss import DocumentSecurityStore
from pyhanko_certvalidator import ValidationContext

ROOT = Path(__file__).parent.parent
TOKENS = ROOT / ".dev/test-tokens"
APP = ROOT / "target/debug/dsc-signer"
CASES = {
    "two-fields.pdf": [("asha", ["--field", "Buyer"]), ("ravi", ["--field", "Seller"])],
    "two-fields-compact.pdf": [("asha", ["--field", "Buyer"]), ("ravi", ["--field", "Seller"])],
    "no-form.pdf": [("meera", ["--new-box", "2,72,100,252,160"]), ("asha", ["--new-box", "1,72,100,252,160"])],
    "rotated.pdf": [("asha", ["--new-box", "1,72,100,132,280"])],
    "nested-field.pdf": [("ravi", ["--field", "company.director"])],
    "lock-all.pdf": [("asha", ["--field", "Buyer"])],
}


def sign(folder, fixture, steps):
    current = ROOT / "tests/fixtures" / fixture
    for number, (token, args) in enumerate(steps):
        ports = folder / f"{fixture}-{number}"
        shutil.copytree(TOKENS / "tokens" / token, ports)
        conf = folder / f"{fixture}-{number}.conf"
        conf.write_text(f"directories.tokendir = {ports}\n")
        output = folder / f"{number}-{fixture}"
        subprocess.run(
            [APP, "--driver", TOKENS / "driver", "sign", current, "-o", output, "--pin-stdin", *args],
            input=b"123456", check=True, stdout=subprocess.DEVNULL,
            env={**os.environ, "SOFTHSM2_CONF": str(conf)},
        )
        current = output
    return current


def sign_with_ltv(folder):
    """Two signatures with long-term validation data from a local CA, which then stops."""
    authority = folder / "authority"
    authority.mkdir()
    server = subprocess.Popen(
        [sys.executable, ROOT / "scripts/test_ca.py", authority],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    assert server.stdout.readline() == b"ready\n"
    current = ROOT / "tests/fixtures/two-fields.pdf"
    for field in ("Buyer", "Seller"):
        output = folder / f"ltv-{field}.pdf"
        subprocess.run(
            [APP, "--driver", TOKENS / "driver", "sign", current, "-o", output,
             "--pin-stdin", "--ltv", "--field", field],
            input=b"123456", check=True, stdout=subprocess.DEVNULL,
            env={**os.environ, "SOFTHSM2_CONF": str(authority / "online.conf")},
        )
        current = output
    server.communicate()
    return current


def check_ltv(path, root):
    """Checks the file with only the data that it contains, and with no connection."""
    problems = []
    with open(path, "rb") as file:
        reader = PdfFileReader(file, strict=True)
        for signature in reader.embedded_signatures:
            store = DocumentSecurityStore.read_dss(reader)
            trust = store.as_validation_context({
                "trust_roots": [load_cert_from_pemder(root)],
                "allow_fetching": False, "revocation_mode": "require"})
            status = validate_pdf_signature(signature, trust)
            print(f"  {signature.field_name}: {status.summary()}")
            if not status.bottom_line:
                problems.append(status.pretty_print_details())
    return problems


def check(path, count):
    trust = ValidationContext(trust_roots=[load_cert_from_pemder(TOKENS / "pki/root.pem")])
    problems = []
    with open(path, "rb") as file:
        reader = PdfFileReader(file, strict=True)
        signatures = reader.embedded_signatures
        if len(signatures) != count:
            problems.append(f"{len(signatures)} signatures, not {count}")
        for signature in signatures:
            status = validate_pdf_signature(signature, trust)
            print(f"  {signature.field_name}: {status.summary()}")
            if not status.bottom_line:
                problems.append(status.pretty_print_details())
    return problems


def main():
    keep = Path(sys.argv[1]) if len(sys.argv) > 1 else None
    failed = False
    with tempfile.TemporaryDirectory() as name, ThreadPoolExecutor(3) as pool:
        folder = Path(name)
        jobs = {f: pool.submit(sign, folder, f, steps) for f, steps in CASES.items()}
        ltv = pool.submit(sign_with_ltv, folder)
        for fixture, job in jobs.items():
            print(fixture)
            path = job.result()
            for problem in check(path, len(CASES[fixture])):
                failed = True
                print("  PROBLEM:", problem)
            if keep:
                shutil.copy(path, keep / fixture)
        print("long-term validation")
        path = ltv.result()
        for problem in check_ltv(path, folder / "authority/root.pem"):
            failed = True
            print("  PROBLEM:", problem)
        if keep:
            shutil.copy(path, keep / "ltv.pdf")
    print("FAILED" if failed else "All signatures are correct.")
    sys.exit(failed)


main()
