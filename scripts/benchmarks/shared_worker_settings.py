"""Worker settings shared by native and USB capture replays."""


def add_options(parser):
    parser.add_argument('--conversion-workers', type=int, default=30)
    parser.add_argument('--encoder-workers', type=int, default=1)


def valid(args):
    return 1 <= args.conversion_workers <= 128 and 1 <= args.encoder_workers <= 128


def receipt(args, report):
    requested = report['conversion_workers_requested'], report['encoder_workers_requested']
    if requested != (args.conversion_workers, args.encoder_workers):
        raise RuntimeError('Replay worker requests differ from its arguments')
    return requested, report['encoder_workers_effective']


def verify_pair(receipts):
    if receipts[0] != receipts[1]:
        raise RuntimeError('FIFO and shared replays used different worker settings')
