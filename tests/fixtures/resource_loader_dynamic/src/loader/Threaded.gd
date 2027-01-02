extends Node

func load_any(p: String):
    return ResourceLoader.load_threaded_request(p)
