extends Node

const RL := ResourceLoader

func request_target():
    return RL.load_threaded_request("res://src/data/ThreadTarget.tres")
