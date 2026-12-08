#!/usr/bin/env bash
# Builds one suite of the Oryxis apt repository (served from
# dl.oryxis.app/apt) in a directory that already holds that suite's
# published pool and dists, adding the given .deb files and keeping the
# newest KEEP versions per architecture.
#
#   build_apt_repo.sh <repo-dir> <stable|nightly> <new.deb>...
#
# Each suite owns its own pool and its own dists, so the two are built,
# uploaded and pruned independently and one never indexes, offers or
# prunes the other's packages:
#
#   stable   pool/main/o/oryxis/      dists/stable/
#   nightly  pool/nightly/o/oryxis/   dists/nightly/
#
#   dists/<suite>/main/binary-<arch>/Packages{,.gz}
#   dists/<suite>/main/binary-<arch>/by-hash/SHA256/<hash>
#   dists/<suite>/{Release,InRelease,Release.gpg}
#
# Both suites carry the same package, `oryxis`: a nightly is versioned
# `<crate>+nightly.<run>.<attempt>.g<sha>`, which sorts above the release
# it follows and below the next one, so a machine with the nightly suite
# enrolled (resources/apt/oryxis-nightly.sources) upgrades onto it.
#
# The indexes are published by hash (`Acquire-By-Hash: yes`): apt fetches
# `by-hash/SHA256/<hash>` named in the InRelease it just read, so an edge
# cache holding an older Packages, or a reader between two uploads, never
# meets an index whose hash its InRelease does not list. The generation
# the new Release supersedes is always kept (an edge or a client may hold
# its InRelease for a while yet, however old the files are); anything
# older goes once it is BYHASH_KEEP_MINUTES old (default a day).
#
# The signing key must already be in the gpg keyring (GNUPGHOME); it is
# the repository key whose public half the .deb installs as
# /usr/share/keyrings/oryxis-archive-keyring.gpg. Run from anywhere.
set -euo pipefail

repo=$1
suite=$2
shift 2
keep=${KEEP:-3}
byhash_keep=${BYHASH_KEEP_MINUTES:-1440}
archs=(amd64 arm64)

case "$suite" in
    stable) pool="pool/main/o/oryxis" ;;
    nightly) pool="pool/nightly/o/oryxis" ;;
    *) echo "unknown suite $suite" >&2; exit 1 ;;
esac
pool_root=${pool%/o/oryxis}
dists="dists/$suite"

mkdir -p "$repo/$pool"
for deb in "$@"; do
    pkg=$(dpkg-deb -f "$deb" Package)
    ver=$(dpkg-deb -f "$deb" Version)
    arch=$(dpkg-deb -f "$deb" Architecture)
    if [ "$pkg" != oryxis ]; then
        echo "$deb is package $pkg, not oryxis" >&2
        exit 1
    fi
    case " ${archs[*]} " in
        *" $arch "*) ;;
        *) echo "unexpected architecture $arch in $deb" >&2; exit 1 ;;
    esac
    # A nightly in the stable suite would be offered to every stable
    # machine (it sorts above the release), a release in the nightly
    # suite would sit there forever: the version says which suite it is.
    case "$suite:$ver" in
        nightly:*+nightly.*) ;;
        stable:*+nightly.*) echo "$deb ($ver) is a nightly, refused in the stable suite" >&2; exit 1 ;;
        nightly:*) echo "$deb ($ver) is not a nightly, refused in the nightly suite" >&2; exit 1 ;;
        stable:*) ;;
    esac
    cp "$deb" "$repo/$pool/${pkg}_${ver}_${arch}.deb"
done

cd "$repo"

# Keep the newest versions per architecture, ordered as dpkg orders them
# (`sort -V` does not know that `~` sorts before the empty string).
for arch in "${archs[@]}"; do
    files=()
    for f in "$pool"/*_"$arch".deb; do
        [ -e "$f" ] && files+=("$f")
    done
    for (( i = 1; i < ${#files[@]}; i++ )); do
        cur=${files[$i]}
        cur_ver=$(dpkg-deb -f "$cur" Version)
        j=$(( i - 1 ))
        while (( j >= 0 )) && dpkg --compare-versions "$(dpkg-deb -f "${files[$j]}" Version)" gt "$cur_ver"; do
            files[j + 1]=${files[$j]}
            j=$(( j - 1 ))
        done
        files[j + 1]=$cur
    done
    excess=$(( ${#files[@]} - keep ))
    for (( i = 0; i < excess; i++ )); do
        echo "pruning ${files[$i]}"
        rm -f "${files[$i]}"
    done
done

for arch in "${archs[@]}"; do
    dir="$dists/main/binary-$arch"
    mkdir -p "$dir"
    rm -f "$dir/Packages" "$dir/Packages.gz"
    apt-ftparchive --arch "$arch" packages "$pool_root" > "$dir/Packages"
    gzip -9 -n -k "$dir/Packages"
done

sha256_of_release() {
    awk '/^SHA256:/{on=1; next} /^[^ ]/{on=0} on{print $1}' "$1"
}

# What the published Release names: the generation this run supersedes.
previous=()
if [ -f "$dists/Release" ]; then
    mapfile -t previous < <(sha256_of_release "$dists/Release")
fi

# `release` hashes every file under the directory, so the old Release
# files go first and the new one is written outside and moved in. The
# by-hash copies are written by the same pass (DoByHash); SHA256 is the
# one hash listed, which is also the one apt picks. Its own by-hash
# cleanup keeps the newest three FILES per directory by mtime, which is
# not a generation (two indexes each) and would drop the one superseded
# here; the pruning below decides instead.
rm -f "$dists/Release" "$dists/InRelease" "$dists/Release.gpg"
apt-ftparchive \
    -o APT::FTPArchive::DoByHash=true \
    -o APT::FTPArchive::By-Hash-Keep=1000000 \
    -o APT::FTPArchive::MD5=false \
    -o APT::FTPArchive::SHA1=false \
    -o APT::FTPArchive::SHA512=false \
    -o APT::FTPArchive::Release::Origin=Oryxis \
    -o APT::FTPArchive::Release::Label=Oryxis \
    -o "APT::FTPArchive::Release::Suite=$suite" \
    -o "APT::FTPArchive::Release::Codename=$suite" \
    -o "APT::FTPArchive::Release::Architectures=${archs[*]}" \
    -o APT::FTPArchive::Release::Components=main \
    -o "APT::FTPArchive::Release::Description=Oryxis SSH client ($suite)" \
    release "$dists" > Release.tmp
mv Release.tmp "$dists/Release"

# Older by-hash generations: never the one this Release names nor the
# one it supersedes, the rest once a client cannot still be reading them.
mapfile -t current < <(sha256_of_release "$dists/Release")
keep_names=" ${current[*]} ${previous[*]} "
while IFS= read -r -d '' f; do
    name=${f##*/}
    case "$keep_names" in
        *" $name "*) continue ;;
    esac
    echo "pruning $f"
    rm -f "$f"
done < <(find "$dists" -path '*/by-hash/SHA256/*' -type f -mmin "+$byhash_keep" -print0)

gpg --batch --yes --digest-algo SHA512 --clearsign -o "$dists/InRelease" "$dists/Release"
gpg --batch --yes --digest-algo SHA512 --armor --detach-sign -o "$dists/Release.gpg" "$dists/Release"

ls -la "$pool"
