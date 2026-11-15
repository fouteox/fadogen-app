#!/bin/bash
# Usage: big-table.sh <name> <rows>
# A table of <rows> rows of 1 KB in the native database of <name>, so the
# copy into the member lasts long enough to be cut.
set -euo pipefail
export BENCH_NAME=$1
. "$(dirname "$0")/env.sh"
mariadb_native "$1" <<SQL
SET SESSION cte_max_recursion_depth = $2;
DROP TABLE IF EXISTS big_rows;
CREATE TABLE big_rows (id INT PRIMARY KEY, payload VARCHAR(1024));
INSERT INTO big_rows
  WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < $2)
  SELECT i, REPEAT(SHA2(i, 256), 16) FROM n;
SELECT COUNT(*) AS big_rows, ROUND(SUM(LENGTH(payload)) / 1048576) AS mib FROM big_rows;
SQL
