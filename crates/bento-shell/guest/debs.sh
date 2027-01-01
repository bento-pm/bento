# Downloads all the packages of the image at once: sourced by unkernel's Debian build, before it takes them one by one from
# the same place. A failure here only makes it slower: it checks each file, and downloads again what is missing or wrong.
sed -nE "s|^'http://deb.debian.org/([^/]+)/([^']+)' .*|\\1 \\2|p" "$distro_out/$gen.uris" | while read -r archive path; do
    printf -v path '%b' "${path//%/\\x}"
    printf 'url = "https://snapshot.debian.org/archive/%s/%s/%s"\noutput = "%s"\n' \
        "$archive" "$DEBIAN_LISTS_SNAPSHOT" "$path" "$dl/debian-pool/$archive/$path"
done | curl -fsSL --retry 3 --parallel --parallel-max 8 --create-dirs -K - || echo "Some packages are not there yet" >&2
