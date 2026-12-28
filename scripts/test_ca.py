"""A small certificate authority with web addresses, for the long-term validation tests.

    python3 scripts/test_ca.py FOLDER

Makes simulated tokens in FOLDER/tokens and prints "ready". The tokens contain no CA
certificates, so the app must download them. The servers stop when the standard input
closes. Run setup-test-tokens.sh first. Needs OpenSSL 3.
"""
import http.server
import subprocess
import sys
import threading
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
HSM = ROOT / ".dev/softhsm-src/build/src"
PIN = "123456"
SERIALS = {"online": "1001", "revoked": "1002"}


def run(*args, **options):
    return subprocess.run([str(arg) for arg in args], check=True, capture_output=True, **options)


def certificate(folder, name, common_name, extensions, issuer=None, serial="01"):
    paths = {kind: folder / f"{name}.{kind}" for kind in ("key", "csr", "ext", "pem", "cer")}
    run("openssl", "req", "-new", "-newkey", "rsa:2048", "-nodes", "-keyout", paths["key"],
        "-subj", f"/C=IN/O=Test only/CN={common_name}", "-out", paths["csr"])
    paths["ext"].write_text("\n".join(["subjectKeyIdentifier=hash", *extensions]) + "\n")
    signer = ["-key", paths["key"]] if issuer is None else [
        "-CA", folder / f"{issuer}.pem", "-CAkey", folder / f"{issuer}.key"]
    run("openssl", "x509", "-req", "-in", paths["csr"], "-extfile", paths["ext"], "-days", "365",
        "-set_serial", f"0x{serial}", *signer, "-out", paths["pem"])
    run("openssl", "x509", "-in", paths["pem"], "-outform", "DER", "-out", paths["cer"])


def token(folder, name):
    tokens = folder / "tokens" / name
    tokens.mkdir(parents=True)
    conf = folder / f"{name}.conf"
    conf.write_text(f"directories.tokendir = {tokens}\n")
    driver = (ROOT / ".dev/test-tokens/driver").resolve()
    for args in (
        ["--init-token", "--free", "--label", name, "--so-pin", "12345678"],
        ["--import", folder / f"{name}.key", "--token", name, "--label", "key", "--id", "01"],
        ["--import", folder / f"{name}.pem", "--import-type", "cert", "--token", name,
         "--label", "cert", "--id", "01"],
    ):
        run(HSM / "bin/util/softhsm2-util", "--module", driver, "--pin", PIN, *args,
            env={"SOFTHSM2_CONF": str(conf)})


def make(folder, url):
    ca = ["basicConstraints=critical,CA:TRUE", "keyUsage=critical,keyCertSign,cRLSign"]
    certificate(folder, "root", "Online Root", ca)
    # The root gives a list of revoked certificates, and the CA answers requests.
    certificate(folder, "ca", "Online CA", [
        *ca, f"authorityInfoAccess=caIssuers;URI:{url}/root.cer",
        f"crlDistributionPoints=URI:{url}/root.crl"], "root", "11")
    certificate(folder, "responder", "Online OCSP", [
        "extendedKeyUsage=OCSPSigning", "noCheck=ignored"], "ca", "21")
    for name, serial in SERIALS.items():
        certificate(folder, name, f"{name.upper()} TEST", [
            "basicConstraints=CA:FALSE", "keyUsage=critical,digitalSignature,nonRepudiation",
            f"authorityInfoAccess=OCSP;URI:{url}/ocsp,caIssuers;URI:{url}/ca.pem"], "ca", serial)
        token(folder, name)
    (folder / "index.txt").write_text(
        f"V\t491231235959Z\t\t{SERIALS['online']}\tunknown\t/CN=ONLINE TEST\n"
        f"R\t491231235959Z\t260101000000Z\t{SERIALS['revoked']}\tunknown\t/CN=REVOKED TEST\n")
    (folder / "root-index.txt").write_text("")
    (folder / "crl.conf").write_text(
        "[ca]\ndefault_ca=root\n[root]\n"
        f"database={folder}/root-index.txt\ndefault_md=sha256\ndefault_crl_days=30\n")
    run("openssl", "ca", "-gencrl", "-config", folder / "crl.conf", "-cert", folder / "root.pem",
        "-keyfile", folder / "root.key", "-out", folder / "root.crl.pem")
    run("openssl", "crl", "-in", folder / "root.crl.pem", "-outform", "DER", "-out", folder / "root.crl")


def handler(folder):
    class Handler(http.server.BaseHTTPRequestHandler):
        def answer(self, content):
            self.send_response(200 if content else 404)
            self.send_header("Content-Length", str(len(content)))
            self.end_headers()
            self.wfile.write(content)

        def do_GET(self):
            public = ("/root.cer", "/ca.pem", "/root.crl")
            self.answer((folder / self.path[1:]).read_bytes() if self.path in public else b"")

        def do_POST(self):
            request = folder / f"request-{threading.get_ident()}"
            request.write_bytes(self.rfile.read(int(self.headers["Content-Length"])))
            answer = request.with_suffix(".answer")
            run("openssl", "ocsp", "-index", folder / "index.txt", "-CA", folder / "ca.pem",
                "-rsigner", folder / "responder.pem", "-rkey", folder / "responder.key",
                "-ndays", "1", "-reqin", request, "-respout", answer)
            self.answer(answer.read_bytes())

        def log_message(self, *args):
            pass

    return Handler


def main():
    folder = Path(sys.argv[1]).resolve()
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler(folder))
    make(folder, f"http://127.0.0.1:{server.server_port}")
    threading.Thread(target=server.serve_forever, daemon=True).start()
    print("ready", flush=True)
    sys.stdin.read()


main()
