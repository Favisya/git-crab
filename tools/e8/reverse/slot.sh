# shellcheck shell=bash
# A named pair can coexist with earlier, fenced rehearsals on the same lab.
if [[ -n ${E8_LAB_SLOT:-} ]]; then
    [[ $E8_LAB_SLOT =~ ^e7[0-9a-f]{8}$ ]] || exit 2
    e8_original=e8_${E8_LAB_SLOT}_original
    e8_previous=$e8_original
    e8_converted=e8_${E8_LAB_SLOT}_converted
    e8_destination=$e8_converted
else
    e8_original=e8-324-original
    e8_previous=e8_324_previous
    e8_converted=e8-324-converted
    e8_destination=e8_324_converted
fi
