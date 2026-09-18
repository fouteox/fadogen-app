#!/bin/bash
# Usage: new-project.sh <name> <connection> <db port> <redis port>. A second Laravel tree from the first, its native database created by the native client.
set -eu
name=$1; connection=$2; db_port=$3; redis_port=$4
[ -d ~/Sites/$name ] || cp -a ~/Sites/benchmaria ~/Sites/$name
rm -f ~/Sites/$name/storage/app/bench-*.txt
bash ~/project-setup.sh $name $connection $db_port $redis_port >/dev/null
B=~/fadogen-bench/app/bin
case $connection in
  mysql) $B/mysql/9/bin/mysql -h127.0.0.1 -P$db_port -uroot -e "CREATE DATABASE IF NOT EXISTS $name; SELECT user,host FROM mysql.user WHERE user='root'" ;;
  pgsql) $B/postgresql/18/bin/psql -h 127.0.0.1 -p $db_port -U root -d postgres -tc "SELECT 1 FROM pg_database WHERE datname='$name'" | grep -q 1 || $B/postgresql/18/bin/psql -h 127.0.0.1 -p $db_port -U root -d postgres -c "CREATE DATABASE $name" ;;
esac
