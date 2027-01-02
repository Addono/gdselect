extends Node

const NAME := "tile"
const PATH := "res://data/100%%/%s.tres" % NAME

func load_target():
    return load(PATH)
