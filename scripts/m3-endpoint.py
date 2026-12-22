#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors

"""M3-30 实验 A。默认仅预览，只允许发送下面两段原创微型样本。"""

import argparse
import hashlib
import http.client
import json
import os
import statistics
import time
from urllib.parse import urlsplit

SAMPLES = {
    "zh": ("林青问：“船来了？”沈安说：“还有一刻。”林青说：“我去接人。”", ["林青", "沈安", "林青"]),
    "en": ('Ada asked, “Is it time?” Ray said, “Not yet.” Ada replied, “I can wait.”', ["Ada", "Ray", "Ada"]),
}
ROUNDS = 3
MAX_HTTP = 48
LIMIT = 512


def emit(**metrics):
    print(json.dumps(metrics, ensure_ascii=False, sort_keys=True), flush=True)


def transport(url, token):
    # 直连指定 HTTPS 地址，不跟随跳转，也不把密钥写进参数或诊断。
    def post(body):
        conn = http.client.HTTPSConnection(url.hostname, url.port or 443, timeout=45)
        try:
            conn.request("POST", url.path, json.dumps(body).encode(),
                         {"Authorization": "Bearer " + token, "Content-Type": "application/json"})
            response = conn.getresponse()
            return response.status, json.loads(response.read(2_000_000))
        finally:
            conn.close()
    return post


def stage(post, model, effort, text, names, remaining):
    field = "names" if names is None else "speakers"
    task = ("提取开口的人名，去重。" if names is None else
            "按对白顺序逐句返回说话人，只能选候选名单中的姓名。")
    schema = {"type": "object", "additionalProperties": False, "required": [field],
              "properties": {field: {"type": "array", "items": {"type": "string"}}}}
    body = {"model": model, "max_tokens": LIMIT, "temperature": 0.3,
            "messages": [{"role": "system", "content": task + "返回 JSON 对象，唯一字段 " + field + " 为字符串数组。"},
                         {"role": "user", "content": json.dumps({"text": text, "candidates": names}, ensure_ascii=False)}],
            "response_format": {"type": "json_schema", "json_schema": {"name": field, "schema": schema, "strict": True}}}
    if effort == "low":
        body["reasoning_effort"] = "low"
    result = {"stage": field, "attempts": 0, "downgraded": []}
    start = time.monotonic()
    while True:
        if remaining[0] == 0:
            raise SystemExit("达到请求上限，已停止")
        remaining[0] -= 1
        result["attempts"] += 1
        status, data = post(body)
        if status == 200:
            break
        param = data.get("error", {}).get("param")
        if status not in (400, 422) or param not in ("reasoning_effort", "response_format") or param not in body:
            raise SystemExit(f"HTTP {status}，停止，不重发")
        result["downgraded"].append(param)
        del body[param]
    result["ms"] = round((time.monotonic() - start) * 1000, 2)
    usage = data.get("usage") or {}
    for key in ("prompt_tokens", "completion_tokens", "total_tokens", "cost"):
        value = usage.get(key)
        result[key] = value if type(value) in (int, float) else None
    cached = (usage.get("prompt_tokens_details") or {}).get("cached_tokens")
    result["cache"] = "unknown" if type(cached) is not int else ("hit" if cached > 0 else "miss")
    choice = data["choices"][0]
    result["truncated"] = choice.get("finish_reason") == "length"
    values = []
    try:
        obj = json.loads(choice["message"]["content"])
        values = obj[field]
        valid = (set(obj) == {field} and isinstance(values, list) and 1 <= len(values) <= 3
                 and all(isinstance(v, str) and v.strip() and len(v) <= 48 and v.isprintable() for v in values)
                 and (len(set(values)) == len(values) if names is None else
                      len(values) == 3 and set(values) <= set(names)))
    except (ValueError, TypeError, KeyError):
        valid = False
    result["valid"] = bool(valid and not result["truncated"])
    return (values if result["valid"] else []), result


def experiment(post, model, report=emit):
    remaining = [MAX_HTTP]
    times = {}
    for r in range(ROUNDS):
        for book, (text, gold) in SAMPLES.items():
            errors = {}
            order = ["default", "low"]
            if r % 2:
                order.reverse()
            for effort in order:
                names, first = stage(post, model, effort, text, None, remaining)
                if not names:
                    report(book=book, round=r, effort=effort, first=first)
                    raise SystemExit("角色提取无效或截断，已停止")
                speakers, second = stage(post, model, effort, text, names, remaining)
                errors[effort] = {i for i, target in enumerate(gold) if not speakers or target != speakers[i]}
                report(book=book, round=r, effort=effort, first=first, second=second,
                     missed=len(set(gold) - set(names)), wrong=sorted(errors[effort]))
                if not speakers:
                    raise SystemExit("逐句判定无效或截断，已停止")
                key = (book, effort, first["cache"], second["cache"],
                       bool(first["downgraded"] or second["downgraded"]))
                times.setdefault(key, []).append(first["ms"] + second["ms"])
            report(book=book, round=r, added=sorted(errors["low"] - errors["default"]),
                 fixed=sorted(errors["default"] - errors["low"]))
    for key, durations in times.items():
        report(condition=key, n=len(durations), median_ms=statistics.median(durations),
             range_ms=[min(durations), max(durations)])
    report(http=MAX_HTTP - remaining[0])


def self_test():
    # 完全离线，强制模拟 low 和结构化输出不受支持，也检查截断和缺用量。
    def fake(body):
        for field in ("reasoning_effort", "response_format"):
            if field in body:
                return 400, {"error": {"param": field}}
        sample = json.loads(body["messages"][1]["content"])
        gold = next(v for text, v in SAMPLES.values() if text == sample["text"])
        item = {"names": gold[:2]} if sample["candidates"] is None else {"speakers": gold}
        return 200, {"choices": [{"message": {"content": json.dumps(item)}, "finish_reason": "stop"}]}
    for text, gold in SAMPLES.values():
        names, stats = stage(fake, "mock", "low", text, None, [3])
        assert stats["attempts"] == 3 and names == gold[:2] and stats["total_tokens"] is None
        speakers, stats = stage(fake, "mock", "default", text, names, [2])
        assert stats["attempts"] == 2 and speakers == gold
    def truncated(_):
        return 200, {"choices": [{"message": {"content": '{"names":["A"]}'}, "finish_reason": "length"}]}
    assert not stage(truncated, "mock", "default", "x", None, [1])[0]
    def supported(body):
        return fake({"messages": body["messages"]})
    rows = []
    experiment(supported, "mock", lambda **row: rows.append(row))
    assert rows[-1]["http"] == 24
    assert all(not row["wrong"] for row in rows if "wrong" in row)
    assert len([r for r in rows if r.get("n") == 3]) == 4
    emit(offline=True, fallback=True, truncated_rejected=True, mock_requests=24, http=0)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--url", help="完整 HTTPS 聊天接口地址")
    parser.add_argument("--model")
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--approve-paid-send", help="须先获得本轮授权，再传入预览指纹")
    args = parser.parse_args()
    if args.self_test:
        return self_test()
    if not args.url and not args.model and not args.approve_paid_send:
        emit(offline=True, books=list(SAMPLES), rounds=ROUNDS, max_http=MAX_HTTP)
        return
    url = urlsplit(args.url or "")
    if (url.scheme != "https" or not url.hostname or url.username is not None or url.password is not None
            or not url.path or url.query or url.fragment or not args.model):
        parser.error("需要 HTTPS 地址与模型，不接受内嵌凭据、查询参数或片段")
    plan = [args.url, args.model, SAMPLES, ROUNDS, MAX_HTTP, LIMIT]
    digest = hashlib.sha256(json.dumps(plan, sort_keys=True).encode()).hexdigest()[:20]
    if not args.approve_paid_send:
        emit(offline=True, url=args.url, model=args.model, samples=[s[0] for s in SAMPLES.values()],
             rounds=ROUNDS, max_http=MAX_HTTP, max_output_per_request=LIMIT, fingerprint=digest)
        return
    if args.approve_paid_send != digest or not os.environ.get("AW_M3_API_KEY"):
        raise SystemExit("授权指纹或凭据缺失，未发送")
    emit(fingerprint=digest, model=args.model, rounds=ROUNDS)
    try:
        experiment(transport(url, os.environ["AW_M3_API_KEY"]), args.model)
    except Exception:
        raise SystemExit("请求或解析失败，费用未知，不自动重试") from None


if __name__ == "__main__":
    main()
