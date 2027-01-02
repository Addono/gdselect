extends Node

const RL := ResourceLoader

func load_any(p: String):
    return RL.load(p)
