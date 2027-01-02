extends Node

const TARGET := """res://src/data/""" + """TripleTarget.tres"""
const RAW_TARGET := r"""res://src/data/""" + "RawTarget.tres"
var broad := '''res://src/data/''' + "BroadTarget.tres"

func load_const():
    return load(TARGET)

func load_raw():
    return load(RAW_TARGET)

func load_broad():
    return load(broad)

func load_static():
    return load("""res://src/data/""" + "StaticTarget.tres")
