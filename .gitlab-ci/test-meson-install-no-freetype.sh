#! /bin/bash

set -e

sh ".gitlab-ci/test-meson-install-${FC_BUILD_TYPE}.sh"

r=0

echo -n "*** freetype-devel RPM absence check: " 1>&2
if rpm -q freetype-devel >/dev/null 2>&1; then
  echo "NG - freetype-devel is installed in the container." 1>&2
  r=1
else
  echo "OK" 1>&2
fi

echo -n "*** freetype RPM absence check: " 1>&2
if rpm -q freetype >/dev/null 2>&1; then
  echo "NG - freetype is installed in the container." 1>&2
  r=1
else
  echo "OK" 1>&2
fi

echo -n "*** fcfreetype.h absence check: " 1>&2
if [ -e "$PREFIX/include/fontconfig/fcfreetype.h" ]; then
  echo "NG - fcfreetype.h was installed." 1>&2
  r=1
else
  echo "OK" 1>&2
fi

echo -n "*** fontconfig.pc FreeType absence check: " 1>&2
if grep -qi freetype "$PREFIX"/lib*/pkgconfig/fontconfig.pc; then
  echo "NG - fontconfig.pc references FreeType." 1>&2
  r=1
else
  echo "OK" 1>&2
fi

if [ "$FC_BUILD_TYPE" = "shared" ]; then
  echo -n "*** libfontconfig.so FreeType linkage check: " 1>&2
  if readelf -d "$PREFIX"/lib*/libfontconfig.so | grep -qi freetype; then
    echo "NG - libfontconfig.so links against FreeType." 1>&2
    r=1
  else
    echo "OK" 1>&2
  fi
fi

exit $r
