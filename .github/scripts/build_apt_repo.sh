#!/usr/bin/env bash
# Builds the Oryxis apt repository (served from dl.oryxis.app/apt) in a
# directory that already holds the published pool, adding the given .deb
# files and keeping the newest KEEP versions per architecture.
#
#   build_apt_repo.sh <repo-dir> <new.deb>...
#
# Layout written (flat `stable` suite, one `main` component):
#
#   pool/main/o/oryxis/<package>_<version>_<arch>.deb
#   dists/stable/main/binary-<arch>/Packages{,.gz}
#   dists/stable/{Release,InRelease,Release.gpg}
#
# The signing key must already be in the gpg keyring (GNUPGHOME); it is
# the repository key whose public half the .deb installs as
# /usr/share/keyrings/oryxis-archive-keyring.gpg. Run from anywhere.
set -euo pipefail

repo=$1
shift
keep=${KEEP:-3}
archs=(amd64 arm64)
pool="pool/main/o/oryxis"

mkdir -p "$repo/$pool"
for deb in "$@"; do
    pkg=$(dpkg-deb -f "$deb" Package)
    ver=$(dpkg-deb -f "$deb" Version)
    arch=$(dpkg-deb -f "$deb" Architecture)
    case " ${archs[*]} " in
        *" $arch "*) ;;
        *) echo "unexpected architecture $arch in $deb" >&2; exit 1 ;;
    esac
    cp "$deb" "$repo/$pool/${pkg}_${ver}_${arch}.deb"
done

cd "$repo"

# Keep the newest versions per architecture, ordered as dpkg orders them
# (a pool entry older than KEEP releases is what `apt` would never pick).
for arch in "${archs[@]}"; do
    mapfile -t files < <(
        for f in "$pool"/*_"$arch".deb; do
            [ -e "$f" ] || continue
            printf '%s\t%s\n' "$(dpkg-deb -f "$f" Version)" "$f"
        done | sort -t$'\t' -k1,1 -V | cut -f2
    )
    excess=$(( ${#files[@]} - keep ))
    for (( i = 0; i < excess; i++ )); do
        echo "pruning ${files[$i]}"
        rm -f "${files[$i]}"
    done
done

rm -rf dists
for arch in "${archs[@]}"; do
    dir="dists/stable/main/binary-$arch"
    mkdir -p "$dir"
    apt-ftparchive --arch "$arch" packages pool/main > "$dir/Packages"
    gzip -9 -n -k "$dir/Packages"
done

# `release` hashes every file under the directory, so it is written
# outside and moved in.
apt-ftparchive \
    -o APT::FTPArchive::Release::Origin=Oryxis \
    -o APT::FTPArchive::Release::Label=Oryxis \
    -o APT::FTPArchive::Release::Suite=stable \
    -o APT::FTPArchive::Release::Codename=stable \
    -o "APT::FTPArchive::Release::Architectures=${archs[*]}" \
    -o APT::FTPArchive::Release::Components=main \
    -o "APT::FTPArchive::Release::Description=Oryxis SSH client" \
    release dists/stable > Release.tmp
mv Release.tmp dists/stable/Release

gpg --batch --yes --digest-algo SHA512 --clearsign -o dists/stable/InRelease dists/stable/Release
gpg --batch --yes --digest-algo SHA512 --armor --detach-sign -o dists/stable/Release.gpg dists/stable/Release

ls -la "$pool"
