#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
out=$(mktemp -d "${TMPDIR:-/tmp}/orbit-java-tests.XXXXXXXX")
trap 'rm -rf -- "$out"' EXIT
"${JAVAC:-javac}" -encoding UTF-8 -d "$out" android/src/com/maxim/shtab/InstallResult.java android/src/com/maxim/shtab/MonitorLogic.java tests/java_installer/InstallResultTest.java
"${JAVA:-java}" -cp "$out" com.maxim.shtab.InstallResultTest
