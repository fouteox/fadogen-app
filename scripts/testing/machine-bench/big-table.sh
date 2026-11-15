#!/bin/bash
# Usage: big-table.sh <name> <rows>
# A table of <rows> rows of 1 KB in the native database of <name>, so the
# copy into the member lasts long enough to be cut. The rows come from the
# Sequence engine MariaDB builds in.
set -euo pipefail
export BENCH_NAME=$1
. "$(dirname "$0")/env.sh"
mariadb_native "$1" <<SQL
DROP TABLE IF EXISTS big_rows;
CREATE TABLE big_rows (id INT PRIMARY KEY, payload VARCHAR(1024));
INSERT INTO big_rows SELECT seq, REPEAT(SHA2(seq, 256), 16) FROM seq_1_to_$2;
SELECT COUNT(*) AS big_rows, ROUND(SUM(LENGTH(payload)) / 1048576) AS mib FROM big_rows;
SQL
