extends Node

func run():
    var foo: MultiPropFoo = MultiPropFoo.new()
    return load(foo.paths[0])
