extends Node

func run():
    var foo: ExtBoundaryFoo = ExtBoundaryFoo.new()
    return load(foo.path)
