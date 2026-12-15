#!/usr/bin/env python3
"""Generate a local precompiled formula; no tap publication or source fallback."""
import argparse
import hashlib
import json
from pathlib import Path
from release_common import version

p=argparse.ArgumentParser(description=__doc__)
p.add_argument('--archive',type=Path,required=True)
p.add_argument('--output',type=Path,required=True)
p.add_argument('--name',default='decfit-p3')
a=p.parse_args()
if a.name != 'decfit-p3': p.error('This local acceptance formula has the isolated name decfit-p3')
archive=a.archive.resolve()
h=hashlib.sha256()
with archive.open('rb') as f:
    for chunk in iter(lambda: f.read(1048576), b''): h.update(chunk)
digest=h.hexdigest()
a.output.parent.mkdir(parents=True,exist_ok=True)
a.output.write_text('''class DecfitP3 < Formula
  desc "Local DecFit P3 acceptance package"
  homepage "https://github.com/cryptonerdcn/DecFit"
  url %s
  version "%s"
  sha256 "%s"
  license all_of: ["MIT", "Apache-2.0"]
  depends_on arch: :arm64
  depends_on :macos => :golden_gate
  def install
    # This archive contains precompiled files; no compile fallback exists.
    libexec.install Dir["*"]
    # The ONNX runtime stays beside the packaged CLI in libexec/bin.
    bin.install_symlink libexec/"bin/decfit"
  end
end
''' % (json.dumps(archive.as_uri()),version(),digest))
print(a.output.resolve())
