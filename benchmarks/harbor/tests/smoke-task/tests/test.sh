#!/bin/sh
set -eu
mkdir -p /logs/verifier
if [ "$(cat /work/answer.txt)" = hello ] && [ ! -e /installed-agent/mekugi-home ]; then
    echo 1 > /logs/verifier/reward.txt
else
    echo 0 > /logs/verifier/reward.txt
fi
