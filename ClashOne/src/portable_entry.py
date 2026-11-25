"""Small frozen entry point; excludes the retired Tk UI."""

import sys

if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--self-test":
        from package_check import run

        sys.exit(run(sys.argv[2]))
    from fluent_ui import main

    main()
