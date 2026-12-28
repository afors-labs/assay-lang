#!/bin/sh
# Compiles the subject and the driver into out/.
set -e
cd "$(dirname "$0")"
javac -Xlint:all -Werror -d out ../../../drivers/java/src/assay/Driver.java Pricing.java
