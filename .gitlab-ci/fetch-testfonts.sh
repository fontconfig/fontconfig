#! /bin/bash

set -ex

python3 build-aux/fetch-testfonts.py --target-dir /testfonts
python3 build-aux/fetch-type1-testfonts.py --target-dir /type1testfonts
python3 build-aux/fetch-bitmap-testfonts.py --target-dir /bitmaptestfonts
