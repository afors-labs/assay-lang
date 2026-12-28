#!/bin/sh
# Compiles the subject: GHC 9.4 or later on the PATH, base only.
set -e
cd "$(dirname "$0")"
ghc -O2 -Wall -Werror -i../../../drivers/haskell -outputdir build -o subject Main.hs >/dev/null
