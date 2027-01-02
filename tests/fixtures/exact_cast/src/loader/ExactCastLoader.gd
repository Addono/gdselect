extends Node

const TARGET := "res://src/data/ExactTarget.tres"

func load_target() -> Texture2D:
    return load(TARGET) as Texture2D
