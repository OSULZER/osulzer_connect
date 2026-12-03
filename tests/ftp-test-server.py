"""A throwaway FTP server for the live tests of the file transfer.

Without a server the live tests return at once and count as passed, so a change to the transfer
code is only checked when this runs:

    python -m venv .venv-ftp
    .venv-ftp/Scripts/python -m pip install pyftpdlib      (Linux/macOS: .venv-ftp/bin/python)
    .venv-ftp/Scripts/python tests/ftp-test-server.py <empty folder> [port]

and in another terminal

    OSULZER_CONNECT_TEST_FTP=127.0.0.1:2121:test:secret cargo test -- --test-threads=1 live_ agent_ops_live

It listens on 127.0.0.1 only, knows one made-up user (test / secret) and serves the folder given,
filled with the files the tests expect. Data connections are held to 512 KiB/s, which the tests
that watch transfers run side by side rely on.

On Windows the server now and then answers "550 Permission denied" when many freshly made folders
are deleted (another program still has them open); `delete_and_upload_side_by_side` then fails
without the app being at fault. Run it again.
"""
import os
import sys

from pyftpdlib.authorizers import DummyAuthorizer
from pyftpdlib.handlers import FTPHandler, ThrottledDTPHandler
from pyftpdlib.servers import ThreadedFTPServer


def fill(root: str) -> None:
    """The files the tests download: /a/file1-4.bin, /b/readme.txt, /b/sub/data1-4.bin; /up for uploads."""
    for d in ("a", "b/sub", "up"):
        os.makedirs(os.path.join(root, d), exist_ok=True)
    blob = os.urandom(1_500_000)
    for n in range(1, 5):
        for path in (f"a/file{n}.bin", f"b/sub/data{n}.bin"):
            full = os.path.join(root, path)
            if not os.path.exists(full):
                with open(full, "wb") as f:
                    f.write(blob)
    with open(os.path.join(root, "b", "readme.txt"), "w", newline="\n") as f:
        f.write("hallo\n")


def main() -> None:
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    root = sys.argv[1]
    port = int(sys.argv[2]) if len(sys.argv) > 2 else 2121
    os.makedirs(root, exist_ok=True)
    fill(root)
    auth = DummyAuthorizer()
    auth.add_user("test", "secret", root, perm="elradfmwMT")
    FTPHandler.authorizer = auth
    FTPHandler.passive_ports = range(30100, 30200)
    ThrottledDTPHandler.read_limit = 512 * 1024
    ThrottledDTPHandler.write_limit = 512 * 1024
    FTPHandler.dtp_handler = ThrottledDTPHandler
    ThreadedFTPServer(("127.0.0.1", port), FTPHandler).serve_forever()


if __name__ == "__main__":
    main()
