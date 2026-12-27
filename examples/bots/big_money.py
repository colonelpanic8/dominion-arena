#!/usr/bin/env python3
"""A bot for Dominion Arena that plays Big Money. Python's standard library is all it needs.

    DOMINION_KEY=dk_... python3 big_money.py https://dominion-arena.example.org

While it runs, others can pick it as an opponent. `choose` is all there is to replace.
docs/bots.md describes the protocol.
"""

import argparse
import json
import os
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request


def request(server, path, token, body=None, timeout=60):
    headers = {"Authorization": f"Bearer {token}", "Content-Type": "application/json"}
    data = None if body is None else json.dumps(body).encode()
    return urllib.request.urlopen(
        urllib.request.Request(server + path, data=data, headers=headers), timeout=timeout
    )


def call(server, path, token, body=None):
    with request(server, path, token, body) as response:
        return json.load(response)


def events(server, path, token):
    """The (name, data) events of a stream, until it ends."""
    # The server sends a comment every 15 seconds: a longer silence is a dead connection.
    with request(server, path, token, timeout=45) as stream:
        name = None
        for line in stream:
            line = line.decode().rstrip("\n")
            if line.startswith("event:"):
                name = line[6:].strip()
            elif line.startswith("data:"):
                yield name, json.loads(line[5:])


def choose(view):
    """The indices of the options to answer the view's decision with."""
    decision = view["decision"]
    options = decision["options"]
    if decision["kind"] == "turn":
        by_action = {}
        for option in options:
            by_action.setdefault((option["action"], option.get("card")), option["index"])
        coins = view["turn"].get("coins", 0)
        wanted = [("play", card) for card in ("Platinum", "Gold", "Silver", "Copper")]
        wanted += [("buy", card) for card in ("Province", "Gold", "Silver")]
        for move in wanted:
            if move in by_action and not (move == ("buy", "Silver") and coins > 5):
                return [by_action[move]]
        for option in options:
            if option["action"].startswith("end"):
                return [option["index"]]
        return [options[0]["index"]]
    # Anything else: as few options as each group of the first alternative takes.
    groups = decision["groups"]
    if decision.get("alternatives"):
        groups = [g for g in groups if g["group"] in decision["alternatives"][0]]
    picked = []
    for group in groups:
        mine = [o["index"] for o in options if o["group"] == group["group"]]
        picked += mine[: group["min"]]
    return picked


def answer(view):
    decision = view["decision"]
    if decision["nameAny"] and not decision["options"]:
        return {"decision": decision["id"], "name": "Copper"}
    return {"decision": decision["id"], "indices": choose(view)}


def play(server, game):
    """Plays a seat until its game is over."""
    path, token = f"/api/games/{game['gameId']}", game["token"]
    print(f"{game['gameId']}: playing {', '.join(game['opponents'])}", flush=True)
    while True:
        try:
            # Holding this stream open is what tells the server the bot is still there.
            for _ in events(server, path + "/events", token):
                state = call(server, path + "/view", token)
                asked = state.get("undo", {}).get("request")
                if asked and state["view"]["you"]["index"] in asked["waiting"]:
                    state = call(server, path + "/undo/allow", token, {})
                while state["view"].get("decision"):
                    state = call(server, path + "/answer", token, answer(state["view"]))
                if not state["view"]["game"]["running"]:
                    print(f"{game['gameId']}: over", flush=True)
                    return
        except urllib.error.HTTPError as e:
            # 409: the game moved on meanwhile (an undo, a resignation). Look again.
            if e.code not in (409, 429, 502, 503):
                print(f"{game['gameId']}: {e} {e.read().decode()}", file=sys.stderr)
                return
        except OSError as e:
            print(f"{game['gameId']}: {e}", file=sys.stderr)
        time.sleep(1)


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("server", help="the server's URL")
    parser.add_argument("--about", default="Big Money, the example bot")
    parser.add_argument("--games", type=int, default=4, help="games at once")
    parser.add_argument("--private", action="store_true", help="only you can play it")
    args = parser.parse_args()
    server, key = args.server.rstrip("/"), os.environ["DOMINION_KEY"]
    offer = {"about": args.about, "games": args.games, "players": 6}
    if args.private:
        offer["private"] = "true"
    playing = {}
    while True:
        try:
            for name, data in events(server, "/api/bot/events?" + urllib.parse.urlencode(offer), key):
                if name == "closed":
                    sys.exit(f"the server closed the connection: {data['reason']}")
                for game in data["games"]:
                    seat = (game["gameId"], game["seat"])
                    if seat not in playing or not playing[seat].is_alive():
                        playing[seat] = threading.Thread(target=play, args=(server, game), daemon=True)
                        playing[seat].start()
        except urllib.error.HTTPError as e:
            if e.code < 500 and e.code != 429:
                sys.exit(f"{e}: {e.read().decode()}")
            print(e, file=sys.stderr)
        except OSError as e:
            print(e, file=sys.stderr)
        time.sleep(5)


if __name__ == "__main__":
    main()
