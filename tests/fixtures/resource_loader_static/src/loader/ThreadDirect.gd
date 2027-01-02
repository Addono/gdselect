extends Node

func request_target():
    return ResourceLoader.load_threaded_request("res://src/data/ThreadTarget.tres")
