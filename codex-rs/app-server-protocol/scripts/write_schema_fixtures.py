#!/usr/bin/env python3

import argparse
import os
import subprocess
import sys
from pathlib import Path


def is_compact(env: dict[str, str]) -> bool:
    rtk = env.get("RTK")
    if rtk is not None:
        return rtk != ""
    return not env.get("CI")


def main() -> None:
    parser = argparse.ArgumentParser(
        description="Regenerate vendored app-server schema fixtures"
    )
    parser.add_argument(
        "--schema-root",
        type=Path,
        help="root directory containing the schema fixtures",
    )
    parser.add_argument(
        "-p",
        "--prettier",
        type=Path,
        help="optional Prettier executable used to format TypeScript files",
    )
    parser.add_argument(
        "--experimental",
        action="store_true",
        help="regenerate the precomputed experimental exports",
    )
    args = parser.parse_args()

    workspace_root = Path(__file__).resolve().parents[2]
    repository_schema_root = workspace_root / "app-server-protocol" / "schema"
    schema_root = args.schema_root or repository_schema_root

    env = os.environ.copy()
    env["OPENSSL_STATIC"] = "1"
    env["CODEX_APP_SERVER_SCHEMA_ROOT"] = str(schema_root)
    env["CODEX_APP_SERVER_SCHEMA_EXPERIMENTAL"] = "1" if args.experimental else "0"
    if args.prettier:
        env["CODEX_APP_SERVER_SCHEMA_PRETTIER"] = str(args.prettier)

    compact = is_compact(env)
    command = [
        "cargo",
        "test",
        "--profile",
        "dev-small",
        "-p",
        "codex-app-server-protocol",
        "--lib",
    ]
    if compact:
        command.append("-q")
    command.extend(
        [
            "schema_fixtures_tests::write_schema_fixtures_from_env",
            "--",
            "--exact",
            "--ignored",
        ]
    )

    try:
        subprocess.run(
            command,
            cwd=workspace_root,
            env=env,
            stdout=subprocess.PIPE if compact else None,
            text=True,
            check=True,
        )
    except subprocess.CalledProcessError as error:
        if error.stdout:
            sys.stdout.write(error.stdout)
            sys.stdout.flush()
        raise


if __name__ == "__main__":
    main()
