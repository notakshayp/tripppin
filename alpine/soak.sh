#!/bin/sh
# Soak test for the long-running processes (#126): samples RSS, threads, open fds and CPU of each
# process every INTERVAL seconds for MINUTES minutes, then fails if anything grew.
#
#   alpine/soak.sh [-m MINUTES] [-i SECONDS] [-o CSV] [-x EXERCISE_CMD] [-r MB] [-f FDS] [-t THREADS] [-c CPU%]
#
# Run it on a computer with a live session (the processes are found by command line, read-only
# from /proc). -x runs EXERCISE_CMD in the background every interval, e.g. to open and close
# Ask or switch desktops while sampling. Growth is the mean of the last quarter of the samples
# minus the mean of the second quarter (the first quarter is warm-up). Defaults: 20 minutes,
# 30 s, RSS +8 MB, fds +4, threads +2, mean CPU <= 3 %.
# Exit codes: 0 fine, 1 growth found, 2 usage or nothing to watch.
set -eu

MINUTES=20 INTERVAL=30 OUT=${TMPDIR:-/tmp}/soak.csv EXERCISE= MAXRSS=8 MAXFD=4 MAXTHR=2 MAXCPU=3
while getopts m:i:o:x:r:f:t:c: o; do
	case $o in
		m) MINUTES=$OPTARG ;; i) INTERVAL=$OPTARG ;; o) OUT=$OPTARG ;; x) EXERCISE=$OPTARG ;;
		r) MAXRSS=$OPTARG ;; f) MAXFD=$OPTARG ;; t) MAXTHR=$OPTARG ;; c) MAXCPU=$OPTARG ;;
		*) sed -n '2,13p' "$0"; exit 2 ;;
	esac
done

# label=ERE matched against the whole command line (NULs as spaces). Override with SOAK_WATCH.
WATCH=${SOAK_WATCH:-'shell=tripppin-desktop shell
widgets=tripppin-desktop widgets
widgets-host=tripppin-widgets
tripd=trip( --)? serve
llama=llama-server
ask=tripppin-desktop ask
settings=tripppin-desktop settings'}

CLK=$(getconf CLK_TCK 2>/dev/null || echo 100)
echo "ts,label,pid,rss_kb,threads,fds,cpu_ticks" > "$OUT"

sample() {
	now=$(date +%s)
	printf '%s\n' "$WATCH" | while IFS='=' read -r label re; do
		[ -n "$label" ] || continue
		for d in /proc/[0-9]*; do
			pid=${d#/proc/}
			[ "$pid" != "$$" ] || continue
			cmd=$(cat "$d/cmdline" 2>/dev/null | tr '\0' ' ') || continue
			[ -n "$cmd" ] || continue
			case $cmd in *soak.sh*) continue ;; esac
			printf '%s' "$cmd" | grep -Eq -- "$re" || continue
			rss=$(awk '/^VmRSS:/{print $2}' "$d/status" 2>/dev/null) || continue
			thr=$(awk '/^Threads:/{print $2}' "$d/status" 2>/dev/null) || continue
			fds=$(ls "$d/fd" 2>/dev/null | wc -l)
			# utime + stime; the command name in field 2 may hold spaces, so cut after the last ')'.
			cpu=$(sed 's/^.*) //' "$d/stat" 2>/dev/null | awk '{print $12+$13}') || continue
			echo "$now,$label,$pid,${rss:-0},${thr:-0},$fds,${cpu:-0}"
		done
	done >> "$OUT"
}

END=$(( $(date +%s) + MINUTES * 60 ))
echo "soak: $MINUTES min, every ${INTERVAL}s, into $OUT"
while :; do
	sample
	[ -z "$EXERCISE" ] || { sh -c "$EXERCISE" >/dev/null 2>&1 & }
	[ "$(date +%s)" -lt "$END" ] || break
	sleep "$INTERVAL"
done

awk -F, -v clk="$CLK" -v maxrss="$MAXRSS" -v maxfd="$MAXFD" -v maxthr="$MAXTHR" -v maxcpu="$MAXCPU" '
NR == 1 { next }
{
	k = $2 ":" $3
	n[k]++; ts[k, n[k]] = $1; rss[k, n[k]] = $4; thr[k, n[k]] = $5; fd[k, n[k]] = $6; cpu[k, n[k]] = $7
	if (!(k in seen)) { seen[k] = 1; keys[++nk] = k }
}
function mean(arr, k, a, b,    i, s, c) { s = 0; c = 0; for (i = a; i <= b; i++) { s += arr[k, i]; c++ } return c ? s / c : 0 }
END {
	bad = 0; short = 0
	if (nk == 0) { print "soak: nothing to watch (no matching process)"; exit 2 }
	printf "%-22s %8s %10s %9s %8s %8s %6s\n", "process", "samples", "rss MB", "growth", "fds", "threads", "cpu%"
	for (i = 1; i <= nk; i++) {
		k = keys[i]; c = n[k]
		if (c < 8) { short++; continue }
		q = int(c / 4)
		dr = (mean(rss, k, c - q + 1, c) - mean(rss, k, q + 1, 2 * q)) / 1024
		df = mean(fd, k, c - q + 1, c) - mean(fd, k, q + 1, 2 * q)
		dt = mean(thr, k, c - q + 1, c) - mean(thr, k, q + 1, 2 * q)
		span = ts[k, c] - ts[k, 1]
		cp = span > 0 ? (cpu[k, c] - cpu[k, 1]) / clk / span * 100 : 0
		flag = ""
		if (dr > maxrss) { flag = flag " RSS"; bad = 1 }
		if (df > maxfd) { flag = flag " FDS"; bad = 1 }
		if (dt > maxthr) { flag = flag " THREADS"; bad = 1 }
		if (cp > maxcpu) { flag = flag " CPU"; bad = 1 }
		printf "%-22s %8d %10.1f %+8.1f %+8.1f %+8.1f %6.2f%s\n", k, c, rss[k, c] / 1024, dr, df, dt, cp, flag
	}
	if (short) printf "(%d short-lived processes seen and skipped)\n", short
	if (bad) { print "soak: FAILED (growth or a hot loop above)"; exit 1 }
	print "soak: ok"
}' "$OUT"
