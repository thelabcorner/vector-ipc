import copy
import os
import unittest
import uuid

from vectoripc import Library, Message, TransportError


class VectorIPCTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.lib = Library(os.environ["VECTORIPC_LIBRARY"])

    def test_endpoint_validation(self):
        for name in ("", "a/b", "a\x00b", "é", "x" * 81):
            with self.assertRaises(ValueError):
                self.lib.listen(name)

    @unittest.skipUnless(os.name == "nt", "Windows transport only")
    def test_handle_ownership(self):
        with self.lib.listen("py-" + uuid.uuid4().hex) as server:
            self.assertRaises(TypeError, copy.copy, server)

    @unittest.skipUnless(os.name == "nt", "Windows transport only")
    def test_exchange_and_recovery(self):
        endpoint = "py-" + uuid.uuid4().hex
        with self.lib.listen(endpoint) as server, self.lib.connect(endpoint) as client, server.accept() as peer:
            self.assertFalse(peer.wait_readable(0))
            self.assertTrue(peer.is_open)
            self.assertGreater(peer.peer_pid, 0)
            client.send(Message(1, 256, 9), b"a\x00b")
            self.assertTrue(peer.wait_readable())
            buf = bytearray(32)
            msg, count = peer.receive_into(buf)
            self.assertEqual((msg, bytes(buf[:count])), (Message(1, 256, 9), b"a\x00b"))
            peer.send(Message(2, 256, 9), b"pong")
            with self.assertRaises(TransportError) as caught:
                client.receive_into(bytearray(1))
            self.assertEqual((caught.exception.status, caught.exception.required), (19, 4))
            self.assertTrue(client.is_open)
            peer.send(Message(2, 256, 10), b"")
            self.assertEqual(client.receive_into(bytearray()), (Message(2, 256, 10), 0))
            with self.assertRaises(ValueError):
                client.wait_readable(-1)
            with self.assertRaises(ValueError):
                client.send(Message(0, 256, 1), b"")
            self.assertTrue(client.is_open)
            with self.assertRaises(TransportError) as caught:
                client.receive_into(buf, 10)
            self.assertEqual(caught.exception.status, 7)
            self.assertFalse(client.is_open)

    @unittest.skipIf(os.name == "nt", "POSIX stub only")
    def test_unsupported(self):
        with self.assertRaises(TransportError) as caught:
            self.lib.listen("unsupported")
        self.assertEqual(caught.exception.status, 4)


if __name__ == "__main__":
    unittest.main()
