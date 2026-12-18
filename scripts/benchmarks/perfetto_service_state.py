"""Read the documented Perfetto TracingServiceState readiness fields.

Perfetto v49.0 uses the same fields as the public tracing_service_state.proto.
Unknown fields can be skipped inside the bounded query response.
"""


def varint(data, position):
    value = 0
    for shift in range(0, 64, 7):
        if position == len(data):
            break
        byte = data[position]
        position += 1
        if shift == 63 and byte > 1:
            break
        value |= (byte & 127) << shift
        if byte < 128:
            return value, position
    raise ValueError('invalid Perfetto service state varint')


def field_value(data, position, wire):
    if wire == 0:
        return varint(data, position)
    sizes = {1: 8, 5: 4}
    if wire == 2:
        size, position = varint(data, position)
    elif wire in sizes:
        size = sizes[wire]
    else:
        raise ValueError('invalid Perfetto service state wire type')
    end = position + size
    if end > len(data):
        raise ValueError('truncated Perfetto service state field')
    return data[position:end], end


def fields(data):
    position = 0
    while position < len(data):
        key, position = varint(data, position)
        number, wire = divmod(key, 8)
        if not 0 < number < 1 << 29:
            raise ValueError('invalid Perfetto service state field number')
        value, position = field_value(data, position, wire)
        yield number, wire, value


def selected_fields(data, expected):
    result = {}
    for number, wire, value in fields(data):
        if number not in expected:
            continue
        if wire != expected[number] or number in result:
            raise ValueError('invalid or duplicate Perfetto session field')
        result[number] = value
    return result


def matching_session(data, name):
    session = selected_fields(data, {4: 2, 11: 0})
    return session.get(4) == name, session.get(11) == 1


def trace_started(payload, name):
    target = name.encode('ascii')
    supported = None
    matches = []
    for number, wire, value in fields(memoryview(payload)):
        if number == 7:
            if wire != 0 or supported is not None:
                raise ValueError('invalid Perfetto session listing capability')
            supported = value == 1
        if number == 6:
            if wire != 2:
                raise ValueError('invalid Perfetto session record')
            match, started = matching_session(value, target)
            if match:
                matches.append(started)
    if not supported:
        raise RuntimeError('Perfetto does not report individual trace sessions')
    return unique_match_started(matches)


def unique_match_started(matches):
    if len(matches) > 1:
        raise ValueError('duplicate Perfetto trace session name')
    return bool(matches and matches[0])
