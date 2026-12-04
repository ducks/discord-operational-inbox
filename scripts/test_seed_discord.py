import contextlib
import io
import json
from pathlib import Path
import tempfile
import unittest
from seed_discord import ApiError, build_plan, seed, verify

class FakeDiscord:
    def __init__(self):
        self.counter=10000
        self.posts=0
        self.messages={}
    def call(self, method, route, data=None):
        if method=='GET':
            if route.startswith('/guilds/'):return []
            channel=route.split('/')[2]
            return self.messages.get(channel,[])
        self.counter+=1
        self.posts+=1
        result={'id':str(self.counter)}
        if route.endswith('/messages'):
            assert data['allowed_mentions']=={'parse':[],'replied_user':False}
            assert data['enforce_nonce']
            channel=route.split('/')[2]
            if 'message_reference' in data:
                assert data['message_reference']['message_id'] in {m['id'] for m in self.messages.get(channel,[])}
            self.messages.setdefault(channel,[]).append(result)
        return result

class SeedTests(unittest.TestCase):
    def test_requested_distribution(self):
        plan=build_plan()
        self.assertEqual(len(plan['messages']),1000)
        self.assertEqual(len(plan['channels']),12)
        self.assertEqual(sum(c['threaded'] for c in plan['conversations']),50)
        self.assertEqual(len({m['key'] for m in plan['messages']}),1000)
        self.assertEqual(len({e['scenario'] for e in plan['expectations']}),10)
        self.assertTrue(all(len(m['content'])<2000 for m in plan['messages']))
        counts={c['key']:0 for c in plan['channels']}
        for m in plan['messages']:counts[m['channel']]+=1
        self.assertTrue(all(n>=80 for n in counts.values()))
    def test_resume_is_idempotent_and_verification_detects_missing_messages(self):
        plan=build_plan(40,3)
        client=FakeDiscord()
        with tempfile.TemporaryDirectory() as folder,contextlib.redirect_stdout(io.StringIO()):
            path=Path(folder)/'state.json'
            seed(client,'123',plan,path)
            before=client.posts
            seed(client,'123',plan,path)
            self.assertEqual(client.posts,before)
            state=json.loads(path.read_text())
            result=verify(client,plan,state)
            self.assertEqual(result['verified_messages'],40)
            next(iter(client.messages.values())).pop()
            with self.assertRaises(ApiError):verify(client,plan,state)
            with self.assertRaises(ApiError):seed(client,'999',plan,path)
            self.assertEqual(client.posts,before)

if __name__=='__main__':unittest.main()
