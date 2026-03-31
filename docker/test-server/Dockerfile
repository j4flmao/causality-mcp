FROM ubuntu:22.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y ca-certificates tzdata gawk && rm -rf /var/lib/apt/lists/*
RUN mkdir -p /var/log/app
RUN printf "%s\n%s\n%s\n" \
  "{\"timestamp\":\"2024-01-01T00:00:00Z\",\"level\":\"info\",\"service\":\"api\",\"trace_id\":\"t1\",\"message\":\"start\"}" \
  "{\"timestamp\":\"2024-01-01T00:00:00.100Z\",\"level\":\"info\",\"service\":\"db\",\"trace_id\":\"t1\",\"message\":\"query\"}" \
  "{\"timestamp\":\"2024-01-01T00:00:00.200Z\",\"level\":\"error\",\"service\":\"api\",\"trace_id\":\"t1\",\"message\":\"boom\"}" \
  > /var/log/app/json.log
RUN printf "%s\n%s\n%s\n%s\n" \
  "{\"ts\":1704067200,\"severity\":\"WARN\",\"app\":\"api\",\"req_id\":\"t4\",\"msg\":\"warn-seconds-timestamp\"}" \
  "{\"ts\":1704067200000,\"severity\":\"ERROR\",\"app\":\"api\",\"req_id\":\"t4\",\"msg\":\"error-milliseconds-timestamp\"}" \
  "{\"ts\":1704067200000000000,\"severity\":\"INFO\",\"app\":\"api\",\"req_id\":\"t4\",\"msg\":\"info-nanoseconds-timestamp\"}" \
  "{\"timestamp\":\"2023-12-31T23:59:59Z\",\"level\":\"info\",\"service\":\"api\",\"trace_id\":\"t4\",\"message\":\"clock-skew-back\"}" \
  > /var/log/app/json_hard.log
RUN printf "%s\n%s\n%s\n" \
  "ts=2024-01-01T00:00:00Z level=info service=worker trace_id=t2 msg=\"work start\"" \
  "ts=2024-01-01T00:01:00Z level=error service=worker trace_id=t2 msg=\"failed with unicode ✓\"" \
  "time=2024-01-01T00:02:00Z severity=WARN app=worker msg=\"quote \\\"inside\\\" and spaces\"" \
  > /var/log/app/logfmt.log
RUN printf "%s\n%s\n" \
  "203.0.113.42 - - [01/Jan/2024:00:00:00 +0000] \"GET /api/v1/users HTTP/1.1\" 200 1234 \"-\" \"-\" \"t3\"" \
  "203.0.113.42 - - [01/Jan/2024:00:00:01 +0000] \"POST /api/v1/orders HTTP/1.1\" 503 89 \"-\" \"-\" \"t3\"" \
  > /var/log/app/nginx.log
RUN printf "%s\n" \
  "203.0.113.42 - - [01/Jan/2024:00:00:02 +0000] \"GET /index.html HTTP/1.0\" 200 2326" \
  > /var/log/app/clf.log
RUN printf "%s\n%s\n" \
  "ts=2024-01-01T00:02:00Z level=error service=api trace_id=tdup msg=\"dupe\"" \
  "ts=2024-01-01T00:02:00Z level=error service=api trace_id=tdup msg=\"dupe\"" \
  > /var/log/app/duplicates.log
RUN awk 'BEGIN{for(i=0;i<70000;i++) printf "A"; print ""}' > /var/log/app/longline.log
RUN printf "%s\n%s\n" \
  "{\"timestamp\":\"2024-01-01T00:05:00Z\",\"level\":\"error\",\"service\":\"api\",\"trace_id\":\"tskew\",\"message\":\"later\"}" \
  "{\"timestamp\":\"2024-01-01T00:04:00Z\",\"level\":\"info\",\"service\":\"api\",\"trace_id\":\"tskew\",\"message\":\"earlier\"}" \
  > /var/log/app/skew.log
ENTRYPOINT ["sh","-c","sleep infinity"]
